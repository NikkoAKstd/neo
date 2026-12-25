//! Group Chat rooms (tables `rooms`, `room_events` and `retired_rooms`), the storage half of hermex's
//! « Group Chat ».
//!
//! A room is a name and a frozen list of members (opaque JSON objects, checked by the caller), with an
//! append-only event log: each event takes the next `seq` of its room (1, 2, 3…), and an `event_id`
//! is unique per room, so a retried write finds its first event instead of adding another.
//! A room's log keeps its newest [`MAX_EVENTS_PER_ROOM`] events: past that, the oldest tenth is dropped
//! (the `seq` stay monotonic, a reader just finds the log starting later) instead of refusing new events.
//! Disbanding keeps the row (a tombstone) and reserves the id for good: a disbanded id is never
//! created again, even after the oldest tombstones are pruned.
//!
//! Times are seconds (floats) on the way out, milliseconds in the database.

use crate::sessions::now_ms;
use crate::sql::{params, Connection, OptionalExtension, Row};
use crate::{Result, Store, StoreError};
use serde_json::{json, Value};

/// Longest room id, in characters.
pub const MAX_ROOM_ID_CHARS: usize = 128;
/// Longest room name, in Unicode scalars (what hermex counts).
pub const MAX_ROOM_NAME_CHARS: usize = 200;
/// Most active (not disbanded) rooms.
pub const MAX_ACTIVE_ROOMS: i64 = 256;
/// Disbanded rooms whose rows are kept (the newest); older ones are pruned, their ids stay reserved.
pub const MAX_DISBANDED_ROOMS: i64 = 512;
/// Most events a `read_events` page returns.
pub const MAX_LOG_LIMIT: u32 = 500;
/// Most rooms a `list_rooms` page returns.
pub const MAX_ROOM_LIST_LIMIT: u32 = 500;
/// Events one room keeps; past it the oldest tenth is dropped.
pub const MAX_EVENTS_PER_ROOM: i64 = 50_000;
/// Most bytes of one event (its actor and payload).
pub const MAX_EVENT_JSON_BYTES: usize = 256 * 1024;
/// Most bytes of the members JSON.
pub const MAX_MEMBERS_JSON_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Room {
    pub room_id: String,
    pub name: String,
    /// The frozen member objects, as the creator sent them.
    pub members: Vec<Value>,
    pub authority_gateway_id: String,
    pub authority_epoch: i64,
    pub revision: i64,
    /// Seconds.
    pub created_at: f64,
    pub updated_at: f64,
    pub disbanded_at: Option<f64>,
    /// `seq` of the last event; 0 when the log is empty.
    pub latest_seq: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoomEvent {
    pub room_id: String,
    pub seq: i64,
    pub event_id: String,
    pub kind: String,
    pub actor: Value,
    pub authority_epoch: i64,
    pub payload: Value,
    /// Seconds.
    pub created_at: f64,
}

/// A delta of a room's log after some `seq`.
#[derive(Debug, Clone, PartialEq)]
pub struct EventPage {
    pub events: Vec<RoomEvent>,
    /// `seq` of the last event of the page, else the `since_seq` asked.
    pub cursor: i64,
    pub latest_seq: i64,
    pub has_more: bool,
    pub authority_gateway_id: String,
    pub authority_epoch: i64,
}

/// What a disband leaves: the tombstone and the event that records it.
#[derive(Debug, Clone, PartialEq)]
pub struct Tombstone {
    pub room_id: String,
    pub disbanded_at: f64,
    pub idempotent: bool,
    pub event: RoomEvent,
}

fn secs(ms: i64) -> f64 {
    ms as f64 / 1000.0
}

const ROOM_COLS: &str = "room_id, name, members_json, authority_gateway_id, authority_epoch, \
                         revision, next_seq, created_at, updated_at, disbanded_at";
const EVENT_COLS: &str =
    "room_id, seq, event_id, kind, actor_json, authority_epoch, payload_json, created_at";

fn room_of(r: &Row<'_>) -> crate::sql::Result<Room> {
    let members: String = r.get(2)?;
    let disbanded: Option<i64> = r.get(9)?;
    Ok(Room {
        room_id: r.get(0)?,
        name: r.get(1)?,
        members: serde_json::from_str(&members).unwrap_or_default(),
        authority_gateway_id: r.get(3)?,
        authority_epoch: r.get(4)?,
        revision: r.get(5)?,
        latest_seq: r.get::<_, i64>(6)? - 1,
        created_at: secs(r.get(7)?),
        updated_at: secs(r.get(8)?),
        disbanded_at: disbanded.map(secs),
    })
}

fn event_of(r: &Row<'_>) -> crate::sql::Result<RoomEvent> {
    let actor: String = r.get(4)?;
    let payload: String = r.get(6)?;
    Ok(RoomEvent {
        room_id: r.get(0)?,
        seq: r.get(1)?,
        event_id: r.get(2)?,
        kind: r.get(3)?,
        actor: serde_json::from_str(&actor).unwrap_or(Value::Null),
        authority_epoch: r.get(5)?,
        payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
        created_at: secs(r.get(7)?),
    })
}

fn not_found(room_id: &str) -> StoreError {
    StoreError::NotFound(format!("room {room_id}"))
}

fn is_retired(conn: &Connection, room_id: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM retired_rooms WHERE room_id = ?1",
            params![room_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn load_room(conn: &Connection, room_id: &str) -> Result<Option<Room>> {
    Ok(conn
        .query_row(
            &format!("SELECT {ROOM_COLS} FROM rooms WHERE room_id = ?1"),
            params![room_id],
            room_of,
        )
        .optional()?)
}

fn load_event(conn: &Connection, room_id: &str, event_id: &str) -> Result<Option<RoomEvent>> {
    Ok(conn
        .query_row(
            &format!("SELECT {EVENT_COLS} FROM room_events WHERE room_id = ?1 AND event_id = ?2"),
            params![room_id, event_id],
            event_of,
        )
        .optional()?)
}

/// Appends one event to a live room under its next `seq` and bumps the room (`updated_at`,
/// `revision`). The caller holds the write lock.
#[allow(clippy::too_many_arguments)]
fn append(
    conn: &Connection,
    room: &Room,
    event_id: &str,
    kind: &str,
    actor: &Value,
    payload: &Value,
    now: i64,
    keep: i64,
) -> Result<RoomEvent> {
    // A full log drops its oldest tenth rather than refusing: the room goes on.
    let oldest: Option<i64> = conn
        .query_row(
            "SELECT MIN(seq) FROM room_events WHERE room_id = ?1",
            params![room.room_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if let Some(first) = oldest {
        if room.latest_seq - first + 1 >= keep {
            conn.execute(
                "DELETE FROM room_events WHERE room_id = ?1 AND seq < ?2",
                params![room.room_id, first + (keep / 10).max(1)],
            )?;
        }
    }
    let seq = room.latest_seq + 1;
    conn.execute(
        "INSERT INTO room_events (room_id, seq, event_id, kind, actor_json, authority_epoch, \
           payload_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            room.room_id,
            seq,
            event_id,
            kind,
            actor.to_string(),
            room.authority_epoch,
            payload.to_string(),
            now
        ],
    )?;
    conn.execute(
        "UPDATE rooms SET next_seq = ?2, revision = revision + 1, updated_at = MAX(?3, updated_at) \
         WHERE room_id = ?1",
        params![room.room_id, seq + 1, now],
    )?;
    Ok(RoomEvent {
        room_id: room.room_id.clone(),
        seq,
        event_id: event_id.to_owned(),
        kind: kind.to_owned(),
        actor: actor.clone(),
        authority_epoch: room.authority_epoch,
        payload: payload.clone(),
        created_at: secs(now),
    })
}

fn system_actor(id: &str) -> Value {
    json!({"kind": "system", "id": id})
}

/// Keeps the rows of the newest [`MAX_DISBANDED_ROOMS`] disbanded rooms; the ids of the others stay
/// reserved in `retired_rooms`.
fn prune_disbanded(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM room_events WHERE room_id IN (SELECT room_id FROM rooms \
           WHERE disbanded_at IS NOT NULL ORDER BY disbanded_at DESC, room_id DESC LIMIT -1 OFFSET ?1)",
        params![MAX_DISBANDED_ROOMS],
    )?;
    conn.execute(
        "DELETE FROM rooms WHERE room_id IN (SELECT room_id FROM rooms \
           WHERE disbanded_at IS NOT NULL ORDER BY disbanded_at DESC, room_id DESC LIMIT -1 OFFSET ?1)",
        params![MAX_DISBANDED_ROOMS],
    )?;
    Ok(())
}

impl Store {
    /// Creates a room, or returns the identical existing one (`true`: it already existed). The same
    /// id with another name or other members, or a disbanded id, is a [`StoreError::Conflict`].
    pub async fn create_room(
        &self,
        room_id: &str,
        name: &str,
        members: Vec<Value>,
        authority_gateway_id: &str,
    ) -> Result<(Room, bool)> {
        let members_json = serde_json::to_string(&members)
            .map_err(|_| StoreError::InvalidContent("members cannot be encoded".into()))?;
        if members_json.len() > MAX_MEMBERS_JSON_BYTES {
            return Err(StoreError::TooLarge {
                size: members_json.len(),
                max: MAX_MEMBERS_JSON_BYTES,
            });
        }
        let (room_id, name, gateway) = (
            room_id.to_owned(),
            name.to_owned(),
            authority_gateway_id.to_owned(),
        );
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(crate::sql::TransactionBehavior::Immediate)?;
            if is_retired(&tx, &room_id)? {
                return Err(StoreError::Conflict(
                    "room_id belongs to a disbanded room".into(),
                ));
            }
            if let Some(existing) = load_room(&tx, &room_id)? {
                if existing.disbanded_at.is_some() {
                    return Err(StoreError::Conflict(
                        "room_id belongs to a disbanded room".into(),
                    ));
                }
                let same = existing.name == name
                    && serde_json::to_string(&existing.members).ok().as_deref()
                        == Some(members_json.as_str());
                if !same {
                    return Err(StoreError::Conflict(
                        "room_id already exists with different state".into(),
                    ));
                }
                return Ok((existing, true));
            }
            let active: i64 = tx.query_row(
                "SELECT COUNT(*) FROM rooms WHERE disbanded_at IS NULL",
                [],
                |r| r.get(0),
            )?;
            if active >= MAX_ACTIVE_ROOMS {
                return Err(StoreError::Conflict(
                    "This host has too many active Group Chats. Delete one and try again.".into(),
                ));
            }
            let now = now_ms();
            tx.execute(
                "INSERT INTO rooms (room_id, name, members_json, authority_gateway_id, created_at, \
                   updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![room_id, name, members_json, gateway, now],
            )?;
            let room = load_room(&tx, &room_id)?.ok_or_else(|| not_found(&room_id))?;
            tx.commit()?;
            Ok((room, false))
        })
        .await
    }

    /// Replaces the member list of a live room (a room that follows its shared workspace). Events and
    /// the members' hidden sessions are untouched; a missing or disbanded room is [`StoreError::NotFound`].
    pub async fn set_room_members(&self, room_id: &str, members: Vec<Value>) -> Result<()> {
        let members_json = serde_json::to_string(&members)
            .map_err(|_| StoreError::InvalidContent("members cannot be encoded".into()))?;
        if members_json.len() > MAX_MEMBERS_JSON_BYTES {
            return Err(StoreError::TooLarge {
                size: members_json.len(),
                max: MAX_MEMBERS_JSON_BYTES,
            });
        }
        let room_id = room_id.to_string();
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE rooms SET members_json = ?2 WHERE room_id = ?1 AND disbanded_at IS NULL",
                params![room_id, members_json],
            )?;
            if n == 0 {
                return Err(not_found(&room_id));
            }
            Ok(())
        })
        .await
    }

    /// Appends one event to a live room, idempotently by `event_id`: the same id with the same kind,
    /// actor and payload returns the first event (`true`), with other content it is a
    /// [`StoreError::Conflict`]. A missing or disbanded room is [`StoreError::NotFound`]; a payload over
    /// [`MAX_EVENT_JSON_BYTES`] is [`StoreError::TooLarge`].
    pub async fn append_room_event(
        &self,
        room_id: &str,
        event_id: &str,
        kind: &str,
        actor: Value,
        payload: Value,
    ) -> Result<(RoomEvent, bool)> {
        self.append_room_event_keeping(room_id, event_id, kind, actor, payload, MAX_EVENTS_PER_ROOM)
            .await
    }

    /// [`Store::append_room_event`] keeping at most `keep` events (tests lower it).
    #[doc(hidden)]
    pub async fn append_room_event_keeping(
        &self,
        room_id: &str,
        event_id: &str,
        kind: &str,
        actor: Value,
        payload: Value,
        keep: i64,
    ) -> Result<(RoomEvent, bool)> {
        let size = actor.to_string().len() + payload.to_string().len();
        if size > MAX_EVENT_JSON_BYTES {
            return Err(StoreError::TooLarge {
                size,
                max: MAX_EVENT_JSON_BYTES,
            });
        }
        let (room_id, event_id, kind) = (room_id.to_owned(), event_id.to_owned(), kind.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(crate::sql::TransactionBehavior::Immediate)?;
            let room = load_room(&tx, &room_id)?
                .filter(|r| r.disbanded_at.is_none())
                .ok_or_else(|| not_found(&room_id))?;
            if let Some(first) = load_event(&tx, &room_id, &event_id)? {
                if first.kind != kind || first.actor != actor || first.payload != payload {
                    return Err(StoreError::Conflict(
                        "event_id already exists with different immutable content".into(),
                    ));
                }
                return Ok((first, true));
            }
            let event = append(
                &tx,
                &room,
                &event_id,
                &kind,
                &actor,
                &payload,
                now_ms(),
                keep,
            )?;
            tx.commit()?;
            Ok((event, false))
        })
        .await
    }

    /// Member turns that ran (settled or failed) since `since_ms`, over every room: what
    /// `rooms.max_turns_per_day` counts.
    pub async fn count_room_turns_since(&self, since_ms: i64) -> Result<i64> {
        self.read(move |conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM room_events \
                 WHERE kind IN ('turn.settled', 'turn.failed') AND created_at >= ?1",
                params![since_ms],
                |r| r.get(0),
            )?)
        })
        .await
    }

    /// `(id, title, profile)` of every session, hidden ones included, whose title starts with `prefix`
    /// (the hidden `Group: <room_id>` sessions of the room members).
    pub async fn sessions_titled_with_prefix(
        &self,
        prefix: &str,
    ) -> Result<Vec<(String, String, String)>> {
        let prefix = prefix.to_owned();
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, title, profile FROM sessions \
                 WHERE title IS NOT NULL AND substr(title, 1, length(?1)) = ?1 ORDER BY id",
            )?;
            let rows = stmt
                .query_map(params![prefix], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// One page of rooms, the most recently changed first; disbanded ones only with
    /// `include_disbanded`.
    pub async fn list_rooms(
        &self,
        include_disbanded: bool,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Room>> {
        let limit = limit.clamp(1, MAX_ROOM_LIST_LIMIT);
        self.read(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {ROOM_COLS} FROM rooms WHERE disbanded_at IS NULL OR ?1 \
                 ORDER BY updated_at DESC, room_id ASC LIMIT ?2 OFFSET ?3"
            ))?;
            let rows = stmt
                .query_map(params![include_disbanded, limit, offset], room_of)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// A room; [`StoreError::NotFound`] when it does not exist, or is disbanded and
    /// `include_disbanded` is false.
    pub async fn get_room(&self, room_id: &str, include_disbanded: bool) -> Result<Room> {
        let room_id = room_id.to_owned();
        self.read(move |conn| {
            load_room(conn, &room_id)?
                .filter(|r| include_disbanded || r.disbanded_at.is_none())
                .ok_or_else(|| not_found(&room_id))
        })
        .await
    }

    /// The log of a room after `since_seq`, at most `limit` events (up to [`MAX_LOG_LIMIT`]).
    /// A `since_seq` past the log is [`StoreError::InvalidContent`].
    pub async fn read_room_events(
        &self,
        room_id: &str,
        since_seq: i64,
        limit: u32,
        include_disbanded: bool,
    ) -> Result<EventPage> {
        let room_id = room_id.to_owned();
        let limit = limit.clamp(1, MAX_LOG_LIMIT);
        self.read(move |conn| {
            let room = load_room(conn, &room_id)?
                .filter(|r| include_disbanded || r.disbanded_at.is_none())
                .ok_or_else(|| not_found(&room_id))?;
            if since_seq < 0 || since_seq > room.latest_seq {
                return Err(StoreError::InvalidContent(
                    "since_seq is ahead of the hosted room log".into(),
                ));
            }
            let mut stmt = conn.prepare(&format!(
                "SELECT {EVENT_COLS} FROM room_events WHERE room_id = ?1 AND seq > ?2 \
                 ORDER BY seq ASC LIMIT ?3"
            ))?;
            let events = stmt
                .query_map(params![room_id, since_seq, limit], event_of)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            let cursor = events.last().map_or(since_seq, |e| e.seq);
            Ok(EventPage {
                cursor,
                latest_seq: room.latest_seq,
                has_more: cursor < room.latest_seq,
                authority_gateway_id: room.authority_gateway_id,
                authority_epoch: room.authority_epoch,
                events,
            })
        })
        .await
    }

    /// Renames a live room and appends its `room.renamed` event, atomically. The same `event_id`
    /// again with the same name returns the first event (`true`); with another name it is a
    /// [`StoreError::Conflict`].
    pub async fn rename_room(
        &self,
        room_id: &str,
        event_id: &str,
        name: &str,
    ) -> Result<(Room, RoomEvent, bool)> {
        let (room_id, event_id, name) = (room_id.to_owned(), event_id.to_owned(), name.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(crate::sql::TransactionBehavior::Immediate)?;
            let room = load_room(&tx, &room_id)?
                .filter(|r| r.disbanded_at.is_none())
                .ok_or_else(|| not_found(&room_id))?;
            let payload = json!({"name": name});
            if let Some(first) = load_event(&tx, &room_id, &event_id)? {
                if first.kind != "room.renamed" || first.payload != payload {
                    return Err(StoreError::Conflict(
                        "event_id already exists with different immutable content".into(),
                    ));
                }
                return Ok((room, first, true));
            }
            let now = now_ms();
            tx.execute(
                "UPDATE rooms SET name = ?2 WHERE room_id = ?1",
                params![room_id, name],
            )?;
            let event = append(
                &tx,
                &room,
                &event_id,
                "room.renamed",
                &system_actor("room-control"),
                &payload,
                now,
                MAX_EVENTS_PER_ROOM,
            )?;
            let updated = load_room(&tx, &room_id)?.ok_or_else(|| not_found(&room_id))?;
            tx.commit()?;
            Ok((updated, event, false))
        })
        .await
    }

    /// Tombstones a room for good and records `room.disbanded`. Disbanding a disbanded room (even
    /// one already pruned) returns its tombstone again (`idempotent`); an id that never existed is
    /// [`StoreError::NotFound`].
    pub async fn disband_room(&self, room_id: &str) -> Result<Tombstone> {
        let room_id = room_id.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(crate::sql::TransactionBehavior::Immediate)?;
            let Some(room) = load_room(&tx, &room_id)? else {
                // Pruned long ago: the id stays reserved, and says so.
                if is_retired(&tx, &room_id)? {
                    return Err(StoreError::NotFound(format!(
                        "room {room_id} history expired"
                    )));
                }
                return Err(not_found(&room_id));
            };
            if let Some(at) = room.disbanded_at {
                let event = load_event(&tx, &room_id, "system:room-disbanded")?
                    .ok_or_else(|| StoreError::Corrupt("room disband event is missing".into()))?;
                return Ok(Tombstone {
                    room_id,
                    disbanded_at: at,
                    idempotent: true,
                    event,
                });
            }
            let now = now_ms();
            let event = append(
                &tx,
                &room,
                "system:room-disbanded",
                "room.disbanded",
                &system_actor("room-control"),
                &json!({"room_id": room_id}),
                now,
                MAX_EVENTS_PER_ROOM,
            )?;
            tx.execute(
                "UPDATE rooms SET disbanded_at = ?2 WHERE room_id = ?1",
                params![room_id, now],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO retired_rooms (room_id, retired_at) VALUES (?1, ?2)",
                params![room_id, now],
            )?;
            prune_disbanded(&tx)?;
            tx.commit()?;
            Ok(Tombstone {
                room_id,
                disbanded_at: secs(now),
                idempotent: false,
                event,
            })
        })
        .await
    }
}
