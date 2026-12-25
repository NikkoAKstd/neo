//! `Store` rooms (Group Chat of hermex): creation, log, rename, disband and the reserved ids.

use neo_store::rooms::{MAX_ACTIVE_ROOMS, MAX_DISBANDED_ROOMS};
use neo_store::{Store, StoreError};
use serde_json::{json, Value};

const GW: &str = "neo";

fn store() -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(&dir.path().join("neo.db")).unwrap();
    (s, dir)
}

fn members() -> Vec<Value> {
    vec![
        json!({"member_id": "a", "profile": "default", "handle": "a"}),
        json!({"member_id": "b", "profile": "coder", "handle": "b"}),
    ]
}

#[tokio::test]
async fn a_room_is_created_once_and_a_retry_finds_it() {
    let (s, _d) = store();
    let (room, again) = s.create_room("r1", "Comms", members(), GW).await.unwrap();
    assert!(!again);
    assert_eq!(
        (room.latest_seq, room.revision, room.authority_epoch),
        (0, 1, 1)
    );
    assert_eq!(room.members, members());

    let (same, again) = s.create_room("r1", "Comms", members(), GW).await.unwrap();
    assert!(again);
    assert_eq!(same.revision, 1);

    // Another name or other members under the same id is a conflict, never an overwrite.
    for (name, m) in [("Other", members()), ("Comms", members()[..1].to_vec())] {
        let e = s.create_room("r1", name, m, GW).await.unwrap_err();
        assert!(matches!(e, StoreError::Conflict(_)), "{e}");
    }
}

#[tokio::test]
async fn rooms_list_by_latest_change_and_hide_the_disbanded() {
    let (s, _d) = store();
    for id in ["r1", "r2", "r3"] {
        s.create_room(id, id, members(), GW).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    }
    // A rename moves a room to the front.
    s.rename_room("r1", "e1", "First").await.unwrap();
    let ids = |v: Vec<neo_store::rooms::Room>| v.into_iter().map(|r| r.room_id).collect::<Vec<_>>();
    assert_eq!(
        ids(s.list_rooms(false, 10, 0).await.unwrap()),
        ["r1", "r3", "r2"]
    );
    assert_eq!(ids(s.list_rooms(false, 2, 2).await.unwrap()), ["r2"]);

    s.disband_room("r3").await.unwrap();
    assert_eq!(ids(s.list_rooms(false, 10, 0).await.unwrap()), ["r1", "r2"]);
    assert_eq!(ids(s.list_rooms(true, 10, 0).await.unwrap()).len(), 3);
    assert!(matches!(
        s.get_room("r3", false).await,
        Err(StoreError::NotFound(_))
    ));
    assert!(s.get_room("r3", true).await.unwrap().disbanded_at.is_some());
}

#[tokio::test]
async fn a_rename_is_one_event_and_is_idempotent() {
    let (s, _d) = store();
    s.create_room("r1", "Old", members(), GW).await.unwrap();
    let (room, ev, again) = s.rename_room("r1", "e1", "New").await.unwrap();
    assert!(!again);
    assert_eq!(
        (room.name.as_str(), room.latest_seq, room.revision),
        ("New", 1, 2)
    );
    assert_eq!((ev.seq, ev.kind.as_str()), (1, "room.renamed"));
    assert_eq!(ev.payload, json!({"name": "New"}));

    let (room, ev2, again) = s.rename_room("r1", "e1", "New").await.unwrap();
    assert!(again);
    assert_eq!((ev2.seq, room.latest_seq), (1, 1));

    // The same event id for another name is refused; a new id is a new event.
    let e = s.rename_room("r1", "e1", "Other").await.unwrap_err();
    assert!(matches!(e, StoreError::Conflict(_)), "{e}");
    let (_, ev3, _) = s.rename_room("r1", "e2", "Third").await.unwrap();
    assert_eq!(ev3.seq, 2);
    assert!(matches!(
        s.rename_room("nope", "e", "x").await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn the_log_is_read_in_deltas_after_a_cursor() {
    let (s, _d) = store();
    s.create_room("r1", "R", members(), GW).await.unwrap();
    for i in 1..=5 {
        s.rename_room("r1", &format!("e{i}"), &format!("n{i}"))
            .await
            .unwrap();
    }
    let page = s.read_room_events("r1", 0, 2, false).await.unwrap();
    assert_eq!(
        page.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!((page.cursor, page.latest_seq, page.has_more), (2, 5, true));
    let rest = s
        .read_room_events("r1", page.cursor, 10, false)
        .await
        .unwrap();
    assert_eq!(
        rest.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        [3, 4, 5]
    );
    assert!(!rest.has_more);
    // At the end: nothing new, the cursor stays.
    let none = s.read_room_events("r1", 5, 10, false).await.unwrap();
    assert!(none.events.is_empty());
    assert_eq!(none.cursor, 5);
    assert_eq!(none.authority_gateway_id, GW);
    // Ahead of the log is refused.
    let e = s.read_room_events("r1", 6, 10, false).await.unwrap_err();
    assert!(matches!(e, StoreError::InvalidContent(_)), "{e}");
}

#[tokio::test]
async fn a_disbanded_id_is_reserved_for_good() {
    let (s, _d) = store();
    s.create_room("r1", "R", members(), GW).await.unwrap();
    let t = s.disband_room("r1").await.unwrap();
    assert!(!t.idempotent);
    assert_eq!(t.event.kind, "room.disbanded");
    assert_eq!(t.event.event_id, "system:room-disbanded");

    // Disbanding again returns the same tombstone; nothing more is written.
    let again = s.disband_room("r1").await.unwrap();
    assert!(again.idempotent);
    assert_eq!(
        (again.disbanded_at, again.event.seq),
        (t.disbanded_at, t.event.seq)
    );

    // The id cannot come back, and a disbanded room cannot be renamed.
    let e = s.create_room("r1", "R", members(), GW).await.unwrap_err();
    assert!(matches!(e, StoreError::Conflict(_)), "{e}");
    assert!(matches!(
        s.rename_room("r1", "e", "x").await,
        Err(StoreError::NotFound(_))
    ));
    // An id that never existed is not found.
    assert!(matches!(
        s.disband_room("ghost").await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn old_tombstones_are_pruned_but_their_ids_stay_reserved() {
    let (s, _d) = store();
    let total = MAX_DISBANDED_ROOMS + 3;
    for i in 0..total {
        let id = format!("r{i}");
        s.create_room(&id, "R", members(), GW).await.unwrap();
        s.disband_room(&id).await.unwrap();
    }
    // The three oldest lost their rows: no longer readable even with `include_disbanded`…
    for i in 0..3 {
        let id = format!("r{i}");
        assert!(
            matches!(s.get_room(&id, true).await, Err(StoreError::NotFound(_))),
            "{id}"
        );
        // …but the id is still reserved.
        let e = s.create_room(&id, "R", members(), GW).await.unwrap_err();
        assert!(matches!(e, StoreError::Conflict(_)), "{id}: {e}");
    }
    assert!(s.get_room(&format!("r{}", total - 1), true).await.is_ok());
}

#[tokio::test]
async fn the_number_of_active_rooms_is_bounded() {
    let (s, _d) = store();
    for i in 0..MAX_ACTIVE_ROOMS {
        s.create_room(&format!("r{i}"), "R", vec![], GW)
            .await
            .unwrap();
    }
    let e = s
        .create_room("one-too-many", "R", vec![], GW)
        .await
        .unwrap_err();
    assert!(matches!(e, StoreError::Conflict(_)), "{e}");
    // Disbanding one makes room for another.
    s.disband_room("r0").await.unwrap();
    s.create_room("one-too-many", "R", vec![], GW)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_event_is_appended_once_per_id_and_in_order() {
    let (s, _d) = store();
    s.create_room("r1", "R", members(), GW).await.unwrap();
    let user = json!({"kind": "user", "id": "me"});
    let (e1, again) = s
        .append_room_event(
            "r1",
            "user:1",
            "message.user",
            user.clone(),
            json!({"text": "hi", "thread_id": "t1"}),
        )
        .await
        .unwrap();
    assert!(!again);
    assert_eq!((e1.seq, e1.kind.as_str()), (1, "message.user"));
    let (e2, _) = s
        .append_room_event(
            "r1",
            "mm:1",
            "message.member",
            json!({"kind": "member", "id": "m1"}),
            json!({"text": "yo"}),
        )
        .await
        .unwrap();
    assert_eq!(e2.seq, 2);

    // A retry of the first write finds it; nothing is added.
    let (back, again) = s
        .append_room_event(
            "r1",
            "user:1",
            "message.user",
            user.clone(),
            json!({"text": "hi", "thread_id": "t1"}),
        )
        .await
        .unwrap();
    assert!(again);
    assert_eq!(back.seq, 1);
    assert_eq!(s.get_room("r1", false).await.unwrap().latest_seq, 2);

    // The same id with other content is a conflict.
    let e = s
        .append_room_event(
            "r1",
            "user:1",
            "message.user",
            user,
            json!({"text": "changed", "thread_id": "t1"}),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, StoreError::Conflict(_)), "{e}");

    // A missing or disbanded room takes nothing.
    assert!(matches!(
        s.append_room_event("nope", "x", "message.user", json!({}), json!({}))
            .await,
        Err(StoreError::NotFound(_))
    ));
    s.disband_room("r1").await.unwrap();
    assert!(matches!(
        s.append_room_event("r1", "late", "message.member", json!({}), json!({}))
            .await,
        Err(StoreError::NotFound(_))
    ));
    // Too big is refused before it reaches the log.
    s.create_room("r2", "R", members(), GW).await.unwrap();
    let big = "x".repeat(300 * 1024);
    assert!(matches!(
        s.append_room_event("r2", "big", "message.user", json!({}), json!({"text": big}))
            .await,
        Err(StoreError::TooLarge { .. })
    ));
}

#[tokio::test]
async fn a_full_log_drops_its_oldest_tenth_instead_of_refusing() {
    let (s, _d) = store();
    s.create_room("r1", "R", members(), GW).await.unwrap();
    let user = json!({"kind": "user", "id": "me"});
    for i in 1..=40 {
        s.append_room_event_keeping(
            "r1",
            &format!("e{i}"),
            "message.user",
            user.clone(),
            json!({"text": i}),
            20,
        )
        .await
        .unwrap();
    }
    let page = s.read_room_events("r1", 0, 500, false).await.unwrap();
    let seqs: Vec<i64> = page.events.iter().map(|e| e.seq).collect();
    // The log never grew past its bound, kept the newest events, and its seq stayed monotonic.
    assert!(seqs.len() <= 20 && seqs.len() >= 18, "{seqs:?}");
    assert_eq!(*seqs.last().unwrap(), 40);
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
    assert_eq!(page.latest_seq, 40);
    // An old id that was dropped can be written again; a recent one is still found.
    let (_, again) = s
        .append_room_event_keeping(
            "r1",
            "e40",
            "message.user",
            user.clone(),
            json!({"text": 40}),
            20,
        )
        .await
        .unwrap();
    assert!(again);
}

#[tokio::test]
async fn the_turns_that_ran_are_counted_over_every_room() {
    let (s, _d) = store();
    s.create_room("r1", "R", members(), GW).await.unwrap();
    s.create_room("r2", "R", members(), GW).await.unwrap();
    let gw = json!({"kind": "gateway", "id": GW});
    for (room, id, kind) in [
        ("r1", "a", "turn.settled"),
        ("r1", "b", "turn.failed"),
        ("r2", "c", "turn.settled"),
        // Not turns that ran.
        ("r2", "d", "turn.cancelled"),
        ("r2", "e", "message.member"),
    ] {
        s.append_room_event(room, id, kind, gw.clone(), json!({}))
            .await
            .unwrap();
    }
    assert_eq!(s.count_room_turns_since(0).await.unwrap(), 3);
    let future = i64::MAX / 2;
    assert_eq!(s.count_room_turns_since(future).await.unwrap(), 0);
}
