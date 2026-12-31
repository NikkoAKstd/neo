//! `groups.*` (Group Chat de hermex) : capacités, création, liste, état, journal, renommage et
//! suppression d'un salon. Les requêtes reprennent celles de l'app (`NeoCall.swift`).
#![cfg(unix)]

mod support;

use serde_json::{json, Value};
use support::*;

fn members() -> Value {
    json!([
        {"member_id": "m1", "profile": "default", "handle": "default", "display_name": "Neo"},
        {"member_id": "m2", "profile": "coder", "handle": "coder"},
    ])
}

async fn rpc(c: &mut Client, id: i64, method: &str, params: Value) -> Value {
    call(c, id, method, params).await
}

fn code(r: &Value) -> i64 {
    r["error"]["code"].as_i64().unwrap_or(0)
}

async fn with_coder(c: &mut Client) {
    let r = rpc(c, 1, "profiles.create", json!({"name": "coder"})).await;
    assert!(r["error"].is_null(), "{r}");
}

#[tokio::test]
async fn the_server_announces_what_it_can_do_and_nothing_more() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    let r = rpc(&mut c, 2, "groups.capabilities", json!({})).await;
    let caps = &r["result"];
    assert_eq!(caps["driver"], true);
    assert_eq!(caps["authority_gateway_id"], "neo");
    assert_eq!(caps["max_log_limit"], 500);
    let methods: Vec<&str> = caps["methods"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for m in [
        "groups.list",
        "groups.state",
        "groups.log",
        "groups.create",
        "groups.rename",
        "groups.disband",
    ] {
        assert!(methods.contains(&m), "{m} missing: {methods:?}");
    }
    // Sending, stopping, approving, retrying and continuing are there; discarding is not (upstream
    // offers it only on a « canonical » gateway), so hermex shows Retry alone for an unfinished turn.
    for m in [
        "groups.send",
        "groups.stop",
        "groups.approve",
        "groups.retry",
        "groups.continue",
    ] {
        assert!(methods.contains(&m), "{m} missing");
    }
    assert!(
        !methods.contains(&"groups.discard"),
        "groups.discard must not be announced"
    );
    let seatable: Vec<&str> = caps["seatable_profiles"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        seatable.contains(&"default") && seatable.contains(&"coder"),
        "{seatable:?}"
    );
}

#[tokio::test]
async fn a_room_is_created_idempotently_and_refuses_what_is_wrong() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    let params = json!({"room_id": "room-1", "name": "  Comms  ", "members": members()});
    let r = rpc(&mut c, 2, "groups.create", params.clone()).await;
    let room = &r["result"]["room"];
    assert_eq!(room["room_id"], "room-1");
    assert_eq!(room["name"], "Comms");
    assert_eq!(room["authority_gateway_id"], "neo");
    assert_eq!(
        (room["authority_epoch"].as_i64(), room["revision"].as_i64()),
        (Some(1), Some(1))
    );
    assert_eq!(room["idempotent"], false);
    assert_eq!(room["members"][0]["display_name"], "Neo");

    // A lost reply is retried with the same payload: the same room comes back.
    let again = rpc(&mut c, 3, "groups.create", params).await;
    assert_eq!(again["result"]["room"]["idempotent"], true);
    assert_eq!(again["result"]["room"]["created_at"], room["created_at"]);

    // Same id, other state: 4110, never an overwrite.
    let other = rpc(
        &mut c,
        4,
        "groups.create",
        json!({"room_id": "room-1", "name": "Other", "members": members()}),
    )
    .await;
    assert_eq!(code(&other), 4110, "{other}");

    for (i, bad) in [
        json!({"room_id": "../x", "name": "n", "members": members()}),
        json!({"room_id": "r2", "name": "   ", "members": members()}),
        json!({"room_id": "r2", "name": "n", "members": []}),
        json!({"room_id": "r2", "name": "n", "members": "x"}),
        // A profile that does not exist, a duplicate handle, a member without handle.
        json!({"room_id": "r2", "name": "n", "members": [{"member_id": "a", "profile": "nobody", "handle": "a"}]}),
        json!({"room_id": "r2", "name": "n", "members": [
            {"member_id": "a", "profile": "default", "handle": "same"},
            {"member_id": "b", "profile": "coder", "handle": "SAME"}]}),
        json!({"room_id": "r2", "name": "n", "members": [{"member_id": "a", "profile": "default"}]}),
        // A profile sits once in a room: its hidden session is unique.
        json!({"room_id": "r2", "name": "n", "members": [
            {"member_id": "a", "profile": "default", "handle": "a"},
            {"member_id": "b", "profile": "default", "handle": "b"}]}),
    ]
    .into_iter()
    .enumerate()
    {
        let r = rpc(&mut c, 10 + i as i64, "groups.create", bad.clone()).await;
        assert_eq!(code(&r), 4110, "{bad}: {r}");
    }
    let many: Vec<Value> = (0..13)
        .map(|i| json!({"member_id": format!("m{i}"), "profile": "default", "handle": format!("h{i}")}))
        .collect();
    let r = rpc(
        &mut c,
        30,
        "groups.create",
        json!({"room_id": "r3", "name": "n", "members": many}),
    )
    .await;
    assert_eq!(code(&r), 4110, "{r}");
}

#[tokio::test]
async fn rooms_are_listed_with_a_next_offset_and_read_by_state() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    for i in 0..3 {
        let r = rpc(
            &mut c,
            2 + i,
            "groups.create",
            json!({"room_id": format!("r{i}"), "name": format!("Room {i}"), "members": members()}),
        )
        .await;
        assert!(r["error"].is_null(), "{r}");
        tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    }
    let page = rpc(&mut c, 10, "groups.list", json!({"limit": 2, "offset": 0})).await;
    let ids: Vec<&str> = page["result"]["rooms"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["room_id"].as_str())
        .collect();
    assert_eq!(ids, ["r2", "r1"]);
    assert_eq!(page["result"]["next_offset"], 2);
    let last = rpc(&mut c, 11, "groups.list", json!({"limit": 2, "offset": 2})).await;
    assert_eq!(last["result"]["rooms"].as_array().unwrap().len(), 1);
    assert!(last["result"]["next_offset"].is_null());
    assert_eq!(
        code(&rpc(&mut c, 12, "groups.list", json!({"limit": 0})).await),
        5110
    );

    let st = rpc(&mut c, 13, "groups.state", json!({"room_id": "r0"})).await;
    let result = &st["result"];
    assert_eq!(result["room"]["latest_seq"], 0);
    assert_eq!(result["context"]["routing"], "everyone");
    let status = &result["driver_status"];
    assert_eq!(
        (status["working"].as_bool(), status["blocked"].as_bool()),
        (Some(false), Some(false))
    );
    assert_eq!(status["pending_actions"], json!([]));
    assert_eq!(
        code(&rpc(&mut c, 14, "groups.state", json!({"room_id": "nope"})).await),
        4114
    );
}

#[tokio::test]
async fn a_rename_is_one_event_in_the_log_and_a_retry_adds_none() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    rpc(
        &mut c,
        2,
        "groups.create",
        json!({"room_id": "r1", "name": "Old", "members": members()}),
    )
    .await;

    let r = rpc(
        &mut c,
        3,
        "groups.rename",
        json!({"room_id": "r1", "event_id": "ev-1", "name": "New"}),
    )
    .await;
    assert_eq!(r["result"]["name"], "New");
    assert_eq!(r["result"]["event"]["kind"], "room.renamed");
    assert_eq!(r["result"]["event"]["seq"], 1);
    assert_eq!(r["result"]["event"]["payload"], json!({"name": "New"}));

    let retry = rpc(
        &mut c,
        4,
        "groups.rename",
        json!({"room_id": "r1", "event_id": "ev-1", "name": "New"}),
    )
    .await;
    assert_eq!(retry["result"]["event"]["seq"], 1);
    assert_eq!(retry["result"]["idempotent"], true);
    let clash = rpc(
        &mut c,
        5,
        "groups.rename",
        json!({"room_id": "r1", "event_id": "ev-1", "name": "Other"}),
    )
    .await;
    assert_eq!(code(&clash), 4117, "{clash}");
    assert_eq!(
        code(
            &rpc(
                &mut c,
                6,
                "groups.rename",
                json!({"room_id": "r1", "event_id": "ev-2", "name": " "})
            )
            .await
        ),
        4117
    );
    assert_eq!(
        code(
            &rpc(
                &mut c,
                7,
                "groups.rename",
                json!({"room_id": "nope", "event_id": "ev-9", "name": "x"})
            )
            .await
        ),
        4117
    );

    let log = rpc(
        &mut c,
        8,
        "groups.log",
        json!({"room_id": "r1", "since_seq": 0, "limit": 50}),
    )
    .await;
    let page = &log["result"];
    assert_eq!(page["events"].as_array().unwrap().len(), 1);
    assert_eq!(
        (
            page["cursor"].as_i64(),
            page["latest_seq"].as_i64(),
            page["has_more"].as_bool()
        ),
        (Some(1), Some(1), Some(false))
    );
    assert_eq!(page["authority"], json!({"gateway_id": "neo", "epoch": 1}));
    assert_eq!(page["events"][0]["actor"]["kind"], "system");
    // Nothing new after the cursor keeps it; ahead of the log is refused.
    let none = rpc(
        &mut c,
        9,
        "groups.log",
        json!({"room_id": "r1", "since_seq": 1, "limit": 50}),
    )
    .await;
    assert_eq!(
        (
            none["result"]["events"].as_array().unwrap().len(),
            none["result"]["cursor"].as_i64()
        ),
        (0, Some(1))
    );
    assert_eq!(
        code(
            &rpc(
                &mut c,
                10,
                "groups.log",
                json!({"room_id": "r1", "since_seq": 2, "limit": 50})
            )
            .await
        ),
        4112
    );
    assert_eq!(
        code(
            &rpc(
                &mut c,
                11,
                "groups.log",
                json!({"room_id": "r1", "since_seq": 0, "limit": 501})
            )
            .await
        ),
        4112
    );
}

#[tokio::test]
async fn a_disbanded_room_leaves_the_list_and_its_id_is_never_reused() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    rpc(
        &mut c,
        2,
        "groups.create",
        json!({"room_id": "r1", "name": "R", "members": members()}),
    )
    .await;

    let r = rpc(&mut c, 3, "groups.disband", json!({"room_id": "r1"})).await;
    let t = &r["result"]["tombstone"];
    assert_eq!(t["room_id"], "r1");
    assert_eq!(t["idempotent"], false);
    assert_eq!(t["event"]["kind"], "room.disbanded");
    assert!(t["disbanded_at"].as_f64().unwrap() > 0.0);

    // A lost reply is retried: the same tombstone, nothing more written.
    let again = rpc(&mut c, 4, "groups.disband", json!({"room_id": "r1"})).await;
    assert_eq!(again["result"]["tombstone"]["idempotent"], true);
    assert_eq!(
        again["result"]["tombstone"]["disbanded_at"],
        t["disbanded_at"]
    );

    let listed = rpc(&mut c, 5, "groups.list", json!({})).await;
    assert_eq!(listed["result"]["rooms"], json!([]));
    let all = rpc(&mut c, 6, "groups.list", json!({"include_disbanded": true})).await;
    assert_eq!(all["result"]["rooms"][0]["room_id"], "r1");
    assert!(all["result"]["rooms"][0]["disbanded_at"].as_f64().is_some());

    assert_eq!(
        code(&rpc(&mut c, 7, "groups.state", json!({"room_id": "r1"})).await),
        4114
    );
    let st = rpc(
        &mut c,
        8,
        "groups.state",
        json!({"room_id": "r1", "include_disbanded": true}),
    )
    .await;
    assert!(st["result"]["driver_status"].is_null());
    let reuse = rpc(
        &mut c,
        9,
        "groups.create",
        json!({"room_id": "r1", "name": "R", "members": members()}),
    )
    .await;
    assert_eq!(code(&reuse), 4110, "{reuse}");
    assert_eq!(
        code(&rpc(&mut c, 10, "groups.disband", json!({"room_id": "ghost"})).await),
        4113
    );
}

// ------------------------------------------------------------------ Un membre répond

use neo_testkit::Scripted;
use std::time::Duration;

fn text(chunks: &[&str]) -> Scripted {
    Scripted::Text(chunks.iter().map(|s| s.to_string()).collect())
}

async fn room(c: &mut Client, id: &str, members: Value) {
    let r = rpc(
        c,
        100,
        "groups.create",
        json!({"room_id": id, "name": "Comms", "members": members}),
    )
    .await;
    assert!(r["error"].is_null(), "{r}");
}

async fn say(c: &mut Client, n: i64, room: &str, event: &str, text: &str) -> Value {
    rpc(
        c,
        n,
        "groups.send",
        json!({"room_id": room, "event_id": event, "payload": {"text": text, "thread_id": "t1"}}),
    )
    .await
}

/// The kinds of the log, in order, once `until` of them are there (or the wait runs out).
async fn log_kinds(c: &mut Client, room: &str, until: usize) -> Vec<Value> {
    let mut id = 500;
    for _ in 0..200 {
        id += 1;
        let r = rpc(
            c,
            id,
            "groups.log",
            json!({"room_id": room, "since_seq": 0, "limit": 100}),
        )
        .await;
        let events = r["result"]["events"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if events.len() >= until {
            return events;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the log never reached {until} events");
}

fn kinds(events: &[Value]) -> Vec<&str> {
    events.iter().filter_map(|e| e["kind"].as_str()).collect()
}

#[tokio::test]
async fn a_message_for_one_member_makes_that_member_answer() {
    let srv = start(vec![("You are @coder", vec![text(&["fixed ", "it"])])]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    let caps = rpc(&mut c, 2, "groups.capabilities", json!({})).await;
    assert!(caps["result"]["methods"]
        .as_array()
        .unwrap()
        .contains(&json!("groups.send")));

    let sent = say(&mut c, 3, "room-1", "e1", "  @coder fix the bug  ").await;
    let r = &sent["result"];
    assert_eq!(
        (r["accepted"].as_bool(), r["driver_started"].as_bool()),
        (Some(true), Some(true))
    );
    assert_eq!(r["client_event_id"], "e1");
    assert_eq!(r["event"]["kind"], "message.user");
    assert_eq!(
        r["event"]["payload"],
        json!({"text": "@coder fix the bug", "thread_id": "t1"})
    );
    assert_eq!(r["event"]["actor"]["kind"], "user");
    let user_event_id = r["event"]["event_id"].as_str().unwrap().to_owned();
    assert!(user_event_id.starts_with("user:"));

    let events = log_kinds(&mut c, "room-1", 3).await;
    assert_eq!(
        kinds(&events),
        ["message.user", "message.member", "turn.settled"]
    );
    let reply = &events[1];
    assert_eq!(reply["payload"]["text"], "fixed it");
    assert_eq!(reply["payload"]["member_id"], "m2");
    assert_eq!(reply["payload"]["thread_id"], "t1");
    assert_eq!(reply["payload"]["discussion_event_id"], user_event_id);
    assert_eq!(
        reply["actor"],
        json!({"kind": "member", "id": "m2", "profile": "coder"})
    );
    assert_eq!(events[2]["payload"]["passed"], false);
    assert_eq!(events[2]["payload"]["message_event_id"], reply["event_id"]);

    // Only the member that was named was asked, with who it is and what was said.
    assert!(srv.fake.requests_for("You are @default").is_empty());
    let asked = srv.fake.requests_for("You are @coder");
    assert_eq!(asked.len(), 1);
    let prompt = neo_testkit::first_user_message(&asked[0]).to_owned();
    assert!(
        prompt.contains("Members: @default (Neo), @coder."),
        "{prompt}"
    );
    assert!(
        prompt.trim_end().ends_with("[User] @coder fix the bug"),
        "{prompt}"
    );

    // The member's session is hidden, titled for the room, and in ITS profile.
    let hidden = srv
        .state
        .store
        .sessions_titled(Some("coder"), "Group: room-1", true, 5)
        .await
        .unwrap();
    assert_eq!(hidden.len(), 1);
    assert!(hidden[0].hidden);
    assert!(srv
        .state
        .store
        .sessions_titled(Some("coder"), "Group: room-1", false, 5)
        .await
        .unwrap()
        .is_empty());
    assert!(srv
        .state
        .store
        .sessions_titled(Some("default"), "Group: room-1", true, 5)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_retried_send_is_answered_once() {
    let srv = start(vec![(
        "You are @coder",
        vec![text(&["once"]), text(&["twice"])],
    )])
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    let first = say(&mut c, 3, "room-1", "e1", "@coder hi").await;
    log_kinds(&mut c, "room-1", 3).await;
    let again = say(&mut c, 4, "room-1", "e1", "@coder hi").await;
    assert_eq!(again["result"]["event"]["idempotent"], true);
    assert_eq!(
        again["result"]["event"]["seq"],
        first["result"]["event"]["seq"]
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    let events = log_kinds(&mut c, "room-1", 3).await;
    assert_eq!(events.len(), 3, "{:?}", kinds(&events));
    assert_eq!(srv.fake.requests_for("You are @coder").len(), 1);
    // The same retry key with other text is refused.
    let clash = say(&mut c, 5, "room-1", "e1", "@coder something else").await;
    assert_eq!(code(&clash), 4111, "{clash}");
}

fn replies_to<'a>(events: &'a [Value], user_event_id: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|e| {
            e["kind"] == "message.member" && e["payload"]["discussion_event_id"] == user_event_id
        })
        .collect()
}

#[tokio::test]
async fn a_message_for_everyone_or_several_members_makes_each_of_them_answer() {
    let srv = start(vec![
        (
            "You are @default",
            vec![text(&["d1"]), text(&["d2"]), text(&["d3"])],
        ),
        (
            "You are @coder",
            vec![text(&["c1"]), text(&["c2"]), text(&["c3"]), text(&["c4"])],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    let mut ids = Vec::new();
    // No mention, @all, and two named members: all of them answer.
    for (i, msg) in ["hello everyone", "@all go", "@default @coder both"]
        .iter()
        .enumerate()
    {
        let r = say(&mut c, 10 + i as i64, "room-1", &format!("e{i}"), msg).await;
        ids.push(
            r["result"]["event"]["event_id"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
        // One message at a time keeps the order of the log readable.
        log_kinds(&mut c, "room-1", (i + 1) * 5).await;
    }
    let events = log_kinds(&mut c, "room-1", 15).await;
    for id in &ids {
        let replies = replies_to(&events, id);
        assert_eq!(replies.len(), 2, "{id}");
        let who: Vec<&str> = replies
            .iter()
            .filter_map(|e| e["payload"]["member_id"].as_str())
            .collect();
        assert!(who.contains(&"m1") && who.contains(&"m2"), "{who:?}");
        assert!(replies.iter().all(|e| e["payload"]["round_index"] == 0));
    }
    // A single mention still reaches that member alone.
    say(&mut c, 20, "room-1", "e3", "@coder only you").await;
    let events = log_kinds(&mut c, "room-1", 18).await;
    assert_eq!(events.len(), 18, "{:?}", kinds(&events));
    assert_eq!(srv.fake.requests_for("You are @default").len(), 3);
    assert_eq!(srv.fake.requests_for("You are @coder").len(), 4);
}

#[tokio::test]
async fn a_member_cited_by_another_answers_in_the_next_round() {
    let srv = start(vec![
        (
            "You are @coder",
            vec![text(&["@default what do you think?"])],
        ),
        ("You are @default", vec![text(&["I agree"])]),
    ])
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    say(&mut c, 3, "room-1", "e1", "@coder ask the other").await;
    let events = log_kinds(&mut c, "room-1", 5).await;
    assert_eq!(
        kinds(&events),
        [
            "message.user",
            "message.member",
            "turn.settled",
            "message.member",
            "turn.settled"
        ]
    );
    let (first, second) = (&events[1], &events[3]);
    assert_eq!(
        (
            first["payload"]["member_id"].as_str(),
            first["payload"]["round_index"].as_i64()
        ),
        (Some("m2"), Some(0))
    );
    assert_eq!(
        (
            second["payload"]["member_id"].as_str(),
            second["payload"]["round_index"].as_i64()
        ),
        (Some("m1"), Some(1))
    );
    assert_eq!(
        second["payload"]["discussion_event_id"],
        first["payload"]["discussion_event_id"]
    );
    // The cited member is shown the question AND what the other said.
    let asked = srv.fake.requests_for("You are @default");
    assert_eq!(asked.len(), 1);
    let prompt = neo_testkit::first_user_message(&asked[0]).to_owned();
    assert!(prompt.contains("[User] @coder ask the other"), "{prompt}");
    assert!(
        prompt.contains("[@coder] @default what do you think?"),
        "{prompt}"
    );
    // Nobody is cited any more: it stops there.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(log_kinds(&mut c, "room-1", 5).await.len(), 5);
}

#[tokio::test]
async fn two_members_who_keep_citing_each_other_stop_after_three_rounds() {
    let again = |who: &str| {
        (0..6)
            .map(|_| text(&[&format!("@{who} again")]))
            .collect::<Vec<_>>()
    };
    let srv = start_with(
        vec![
            ("You are @coder", again("default")),
            ("You are @default", again("coder")),
        ],
        |c| {
            c.rooms.max_rounds = 3;
            c.rooms.max_member_messages = 10;
        },
    )
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    say(&mut c, 3, "room-1", "e1", "@coder start").await;
    // user + (member + settled) x 3 rounds + the `bounded` note of the cap.
    let events = log_kinds(&mut c, "room-1", 8).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let events_after = log_kinds(&mut c, "room-1", 8).await;
    assert_eq!(
        events_after.len(),
        events.len(),
        "the discussion went on past its cap"
    );
    let rounds: Vec<i64> = events_after
        .iter()
        .filter(|e| e["kind"] == "message.member")
        .filter_map(|e| e["payload"]["round_index"].as_i64())
        .collect();
    assert_eq!(rounds, [0, 1, 2]);
    assert_eq!(srv.fake.requests().len(), 3);
}

async fn say_in(
    c: &mut Client,
    n: i64,
    room: &str,
    event: &str,
    text: &str,
    thread: &str,
) -> Value {
    rpc(
        c,
        n,
        "groups.send",
        json!({"room_id": room, "event_id": event, "payload": {"text": text, "thread_id": thread}}),
    )
    .await
}

#[tokio::test]
async fn a_newer_message_in_the_same_thread_takes_over_from_a_waiting_one() {
    let fake = neo_testkit::FakeLlm::start_with_delay(
        vec![text(&["a", "b", "c", "d"]), text(&["x", "y"])],
        Duration::from_millis(250),
    );
    let srv = start_in_with(tempfile::tempdir().unwrap(), fake, |_| {}).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(
        &mut c,
        "room-1",
        json!([{"member_id": "m2", "profile": "coder", "handle": "coder"}]),
    )
    .await;
    let first = say_in(&mut c, 3, "room-1", "e0", "@coder first", "t1").await;
    // Let the first turn start, then two more messages queue up behind it in the same thread.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let second = say_in(&mut c, 4, "room-1", "e1", "@coder second", "t1").await;
    let third = say_in(&mut c, 5, "room-1", "e2", "@coder third", "t1").await;
    let (id1, id2, id3) = (
        first["result"]["event"]["event_id"]
            .as_str()
            .unwrap()
            .to_owned(),
        second["result"]["event"]["event_id"]
            .as_str()
            .unwrap()
            .to_owned(),
        third["result"]["event"]["event_id"]
            .as_str()
            .unwrap()
            .to_owned(),
    );
    // 3 user messages + first reply (2) + the second one dropped (1) + the third's reply (2).
    let events = log_kinds(&mut c, "room-1", 8).await;
    let cancelled: Vec<&Value> = events
        .iter()
        .filter(|e| e["kind"] == "turn.cancelled")
        .collect();
    assert_eq!(cancelled.len(), 1, "{:?}", kinds(&events));
    assert_eq!(
        cancelled[0]["payload"]["reason"],
        "superseded_by_newer_user_event"
    );
    assert_eq!(cancelled[0]["payload"]["discussion_event_id"], id2);
    assert_eq!(replies_to(&events, &id1).len(), 1);
    assert_eq!(replies_to(&events, &id2).len(), 0);
    assert_eq!(replies_to(&events, &id3).len(), 1);
    // The model was asked twice, not three times.
    assert_eq!(srv.fake.requests().len(), 2);
}

#[tokio::test]
async fn a_message_in_another_thread_is_not_taken_over() {
    let fake = neo_testkit::FakeLlm::start_with_delay(
        vec![text(&["a", "b", "c", "d"]), text(&["x", "y"]), text(&["z"])],
        Duration::from_millis(250),
    );
    let srv = start_in_with(tempfile::tempdir().unwrap(), fake, |_| {}).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(
        &mut c,
        "room-1",
        json!([{"member_id": "m2", "profile": "coder", "handle": "coder"}]),
    )
    .await;
    say_in(&mut c, 3, "room-1", "e0", "@coder first", "t1").await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    say_in(&mut c, 4, "room-1", "e1", "@coder second", "t2").await;
    // 2 user messages + 2 replies (2 events each).
    let events = log_kinds(&mut c, "room-1", 6).await;
    assert!(
        events.iter().all(|e| e["kind"] != "turn.cancelled"),
        "{:?}",
        kinds(&events)
    );
    assert_eq!(srv.fake.requests().len(), 2);
}

#[tokio::test]
async fn in_a_room_of_one_member_an_unaddressed_message_is_for_that_member() {
    let srv = start(vec![("You are @coder", vec![text(&["on it"])])]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(
        &mut c,
        "solo",
        json!([{"member_id": "m2", "profile": "coder", "handle": "coder"}]),
    )
    .await;
    say(&mut c, 3, "solo", "e1", "please help").await;
    let events = log_kinds(&mut c, "solo", 3).await;
    assert_eq!(
        kinds(&events),
        ["message.user", "message.member", "turn.settled"]
    );
    assert_eq!(events[1]["payload"]["text"], "on it");
}

#[tokio::test]
async fn a_second_message_shows_the_member_only_what_is_new() {
    let srv = start(vec![(
        "You are @coder",
        vec![text(&["first answer"]), text(&["second answer"])],
    )])
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    say(&mut c, 3, "room-1", "e1", "@coder one").await;
    log_kinds(&mut c, "room-1", 3).await;
    say(&mut c, 4, "room-1", "e2", "@coder two").await;
    let events = log_kinds(&mut c, "room-1", 6).await;
    assert_eq!(
        kinds(&events)[3..],
        ["message.user", "message.member", "turn.settled"]
    );
    // The member's own session already holds the first exchange: the second prompt has only "two".
    let asked = srv.fake.requests_for("You are @coder");
    assert_eq!(asked.len(), 2);
    let last_user = asked[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .unwrap()["content"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(last_user.contains("[User] @coder two"), "{last_user}");
    assert!(!last_user.contains("@coder one"), "{last_user}");
}

#[tokio::test]
async fn a_member_that_says_nothing_to_add_stays_silent() {
    let srv = start(vec![("You are @coder", vec![text(&["no_reply"])])]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    say(&mut c, 3, "room-1", "e1", "@coder anything?").await;
    let events = log_kinds(&mut c, "room-1", 2).await;
    assert_eq!(kinds(&events), ["message.user", "turn.settled"]);
    assert_eq!(events[1]["payload"]["passed"], true);
    assert!(events[1]["payload"]["message_event_id"].is_null());
}

#[tokio::test]
async fn a_failed_turn_leaves_a_visible_note_and_the_room_goes_on() {
    let srv = start(vec![(
        "You are @coder",
        vec![Scripted::Status(400), text(&["back"])],
    )])
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    say(&mut c, 3, "room-1", "e1", "@coder try").await;
    let events = log_kinds(&mut c, "room-1", 2).await;
    assert_eq!(kinds(&events), ["message.user", "turn.failed"]);
    assert!(!events[1]["payload"]["error"].as_str().unwrap().is_empty());
    assert_eq!(events[1]["payload"]["member_id"], "m2");
    // The next message is answered.
    say(&mut c, 4, "room-1", "e2", "@coder again").await;
    let events = log_kinds(&mut c, "room-1", 5).await;
    assert_eq!(
        kinds(&events)[2..],
        ["message.user", "message.member", "turn.settled"]
    );
}

#[tokio::test]
async fn a_message_that_cannot_be_taken_is_refused() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    for (i, params) in [
        json!({"room_id": "nope", "event_id": "e", "payload": {"text": "hi", "thread_id": "t1"}}),
        json!({"room_id": "room-1", "event_id": "../e", "payload": {"text": "hi", "thread_id": "t1"}}),
        json!({"room_id": "room-1", "event_id": "e", "payload": {"text": "   ", "thread_id": "t1"}}),
        json!({"room_id": "room-1", "event_id": "e", "payload": {"text": "hi", "thread_id": "../t"}}),
        json!({"room_id": "room-1", "event_id": "e", "payload": {"text": "hi"}}),
        json!({"room_id": "room-1", "event_id": "e", "payload": "hi"}),
        json!({"room_id": "room-1", "event_id": "e", "payload": {"text": "x".repeat(65 * 1024), "thread_id": "t1"}}),
    ]
    .into_iter()
    .enumerate()
    {
        let r = rpc(&mut c, 10 + i as i64, "groups.send", params.clone()).await;
        assert_eq!(code(&r), 4111, "{params}: {r}");
    }
    // A disbanded room takes nothing.
    rpc(&mut c, 30, "groups.disband", json!({"room_id": "room-1"})).await;
    assert_eq!(
        code(&say(&mut c, 31, "room-1", "e9", "@coder hi").await),
        4111
    );
}

#[tokio::test]
async fn the_state_shows_the_member_working_until_it_has_answered() {
    let fake = neo_testkit::FakeLlm::start_with_delay(
        vec![text(&["a", "b", "c", "d"])],
        Duration::from_millis(250),
    );
    let srv = start_in_with(tempfile::tempdir().unwrap(), fake, |_| {}).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(
        &mut c,
        "room-1",
        json!([{"member_id": "m2", "profile": "coder", "handle": "coder"}]),
    )
    .await;
    say(&mut c, 3, "room-1", "e1", "@coder slow").await;
    let mut seen_running = false;
    for i in 0..60 {
        let st = rpc(&mut c, 40 + i, "groups.state", json!({"room_id": "room-1"})).await;
        let status = &st["result"]["driver_status"];
        if status["working"] == true {
            seen_running = true;
            assert_eq!(status["counts"]["running"], 1);
            assert_eq!(status["member_activity"][0]["member_id"], "m2");
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(seen_running, "the member was never seen working");
    let events = log_kinds(&mut c, "room-1", 3).await;
    assert_eq!(kinds(&events)[1], "message.member");
    let st = rpc(&mut c, 200, "groups.state", json!({"room_id": "room-1"})).await;
    assert_eq!(st["result"]["driver_status"]["working"], false);
    assert_eq!(st["result"]["driver_status"]["counts"], json!({}));
}

// ------------------------------------------------------------------ Approbations, arrêt, reprise

use neo_core::ApprovalMode;

fn shell_script() -> Vec<Scripted> {
    vec![
        tool_call("c1", "shell_exec", json!({"command": "echo hi"})),
        text(&["all done"]),
    ]
}

async fn state_of(c: &mut Client, n: i64, room: &str) -> Value {
    rpc(c, n, "groups.state", json!({"room_id": room})).await["result"].clone()
}

/// The first pending action of this kind, once the room shows one (or the wait runs out).
async fn pending_action(c: &mut Client, room: &str, kind: &str) -> Value {
    let mut id = 600;
    for _ in 0..200 {
        id += 1;
        let st = state_of(c, id, room).await;
        if let Some(a) = st["driver_status"]["pending_actions"]
            .as_array()
            .and_then(|a| a.iter().find(|a| a["kind"] == kind))
        {
            return a.clone();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no {kind} action ever showed in the room");
}

async fn manual_room() -> (Srv, Client) {
    let srv = start_with(vec![("You are @coder", shell_script())], |c| {
        c.approvals.mode = ApprovalMode::Manual
    })
    .await;
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("shell_exec".into(), (true, "ran ok".into()));
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    (srv, c)
}

fn approve_params(action: &Value, choice: &str) -> Value {
    json!({
        "room_id": "room-1",
        "member_id": action["member_id"],
        "task_id": action["task_id"],
        "execution_generation": action["execution_generation"],
        "request_id": action["request_id"],
        "choice": choice,
    })
}

#[tokio::test]
async fn a_member_that_needs_an_approval_waits_for_the_user_and_then_goes_on() {
    let (srv, mut c) = manual_room().await;
    say(&mut c, 3, "room-1", "e1", "@coder run it").await;
    let action = pending_action(&mut c, "room-1", "approval").await;
    let free = srv.state.sessions.limiter.available();
    assert_eq!(free, 2, "no slot is held while the card waits");
    assert_eq!(action["member_id"], "m2");
    assert_eq!(action["execution_generation"], 1);
    assert!(action["task_id"].as_str().unwrap().starts_with("task:"));
    assert_eq!(action["approval"]["command"], "echo hi");
    assert!(action["approval"]["choices"]
        .as_array()
        .unwrap()
        .contains(&json!("once")));
    assert!(action["approval"].get("session_id").is_none());
    // From any other page, the list of active turns says which room waits.
    let live = rpc(&mut c, 40, "session.active_list", json!({})).await["result"].clone();
    assert_eq!(live["sessions"][0]["status"], "waiting");
    assert_eq!(live["sessions"][0]["room"]["id"], "room-1");
    assert!(live["sessions"][0]["room"]["name"].is_string());
    // The room says it is blocked and the tool has not run.
    let st = state_of(&mut c, 4, "room-1").await;
    assert_eq!(st["driver_status"]["blocked"], true);
    assert_eq!(st["driver_status"]["counts"]["running"], 1);
    assert!(srv
        .daemon
        .execs()
        .iter()
        .all(|(_, tool, _)| tool != "shell_exec"));

    let r = rpc(&mut c, 5, "groups.approve", approve_params(&action, "once")).await;
    assert_eq!(r["result"]["approved"], true, "{r}");
    let events = log_kinds(&mut c, "room-1", 3).await;
    assert_eq!(
        kinds(&events),
        ["message.user", "message.member", "turn.settled"]
    );
    assert_eq!(events[1]["payload"]["text"], "all done");
    assert_eq!(
        srv.daemon
            .execs()
            .iter()
            .filter(|(_, tool, _)| tool == "shell_exec")
            .count(),
        1
    );
    let st = state_of(&mut c, 6, "room-1").await;
    assert_eq!(st["driver_status"]["pending_actions"], json!([]));
    assert_eq!(st["driver_status"]["blocked"], false);
    // The card is gone: the same answer again finds nothing.
    let again = rpc(&mut c, 7, "groups.approve", approve_params(&action, "once")).await;
    assert!(again["error"].is_object(), "{again}");
}

#[tokio::test]
async fn a_denied_approval_does_not_run_the_tool_and_the_member_still_answers() {
    let (srv, mut c) = manual_room().await;
    say(&mut c, 3, "room-1", "e1", "@coder run it").await;
    let action = pending_action(&mut c, "room-1", "approval").await;
    let r = rpc(&mut c, 4, "groups.approve", approve_params(&action, "deny")).await;
    assert_eq!(r["result"]["approved"], true, "{r}");
    let events = log_kinds(&mut c, "room-1", 3).await;
    assert_eq!(
        kinds(&events),
        ["message.user", "message.member", "turn.settled"]
    );
    assert!(
        srv.daemon
            .execs()
            .iter()
            .all(|(_, tool, _)| tool != "shell_exec"),
        "the tool must not run"
    );
}

#[tokio::test]
async fn an_approval_that_does_not_match_is_refused() {
    let (_srv, mut c) = manual_room().await;
    say(&mut c, 3, "room-1", "e1", "@coder run it").await;
    let action = pending_action(&mut c, "room-1", "approval").await;
    // A newer generation than the one running: stale, and the tool keeps waiting.
    let mut stale = approve_params(&action, "once");
    stale["execution_generation"] = json!(2);
    let r = rpc(&mut c, 4, "groups.approve", stale).await;
    assert_eq!(code(&r), 4001, "{r}");
    assert_eq!(r["error"]["data"]["reason"], "stale_generation");
    // Another request id, another member, an unknown choice, "always" (not offered in a room).
    for (i, edit) in [
        ("request_id", json!("nope")),
        ("member_id", json!("m1")),
        ("choice", json!("maybe")),
        ("choice", json!("always")),
    ]
    .into_iter()
    .enumerate()
    {
        let mut p = approve_params(&action, "once");
        p[edit.0] = edit.1.clone();
        let r = rpc(&mut c, 10 + i as i64, "groups.approve", p).await;
        assert_eq!(code(&r), 5119, "{edit:?}: {r}");
    }
    // Still waiting: the right answer works.
    let ok = rpc(
        &mut c,
        20,
        "groups.approve",
        approve_params(&action, "deny"),
    )
    .await;
    assert_eq!(ok["result"]["approved"], true);
    log_kinds(&mut c, "room-1", 3).await;
}

#[tokio::test]
async fn stop_cancels_what_waits_and_interrupts_what_runs_and_nothing_follows() {
    let fake = neo_testkit::FakeLlm::start_with_delay(
        vec![text(&["a", "b", "c", "d", "e", "f"]), text(&["never"])],
        Duration::from_millis(250),
    );
    let srv = start_in_with(tempfile::tempdir().unwrap(), fake, |c| {
        c.rooms.max_rounds = 3
    })
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(
        &mut c,
        "room-1",
        json!([{"member_id": "m2", "profile": "coder", "handle": "coder"}]),
    )
    .await;
    say_in(&mut c, 3, "room-1", "e0", "@coder first", "t1").await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    // A second message in ANOTHER thread queues behind the first.
    say_in(&mut c, 4, "room-1", "e1", "@coder second", "t2").await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let r = rpc(
        &mut c,
        5,
        "groups.stop",
        json!({"room_id": "room-1", "cancel_id": "stop-1"}),
    )
    .await;
    assert_eq!(r["result"]["cancelled"], 2, "{r}");
    // Until they are gone the tasks show as stopping. The window lasts only as long as the interrupted turn
    // takes to wind down: on a fast machine it is already closed, and nothing is left (never `running`).
    let st = state_of(&mut c, 6, "room-1").await;
    let counts = &st["driver_status"]["counts"];
    assert!(
        counts["stopping"].as_i64().unwrap_or(0) >= 1 || *counts == json!({}),
        "{st}"
    );

    // 2 user messages + the stop note + 2 cancellations.
    let events = log_kinds(&mut c, "room-1", 5).await;
    let mut ks = kinds(&events);
    ks.sort_unstable();
    assert_eq!(
        ks,
        [
            "message.user",
            "message.user",
            "room.stop_requested",
            "turn.cancelled",
            "turn.cancelled"
        ]
    );
    let stop = events
        .iter()
        .find(|e| e["kind"] == "room.stop_requested")
        .unwrap();
    assert_eq!(stop["payload"], json!({"cancel_id": "stop-1"}));
    let reasons: Vec<&str> = events
        .iter()
        .filter(|e| e["kind"] == "turn.cancelled")
        .filter_map(|e| e["payload"]["reason"].as_str())
        .collect();
    assert!(reasons.contains(&"room_stopped"), "{reasons:?}");
    // The queued message never reached the model; no reply was written.
    assert_eq!(srv.fake.requests().len(), 1);
    assert!(events.iter().all(|e| e["kind"] != "message.member"));
    let st = state_of(&mut c, 7, "room-1").await;
    assert_eq!(st["driver_status"]["counts"], json!({}));
    assert_eq!(st["driver_status"]["working"], false);

    // The same stop again changes nothing; a new stop with nothing running cancels nothing.
    let again = rpc(
        &mut c,
        8,
        "groups.stop",
        json!({"room_id": "room-1", "cancel_id": "stop-1"}),
    )
    .await;
    assert_eq!(again["result"]["cancelled"], 0);
    let none = rpc(
        &mut c,
        9,
        "groups.stop",
        json!({"room_id": "room-1", "cancel_id": "stop-2"}),
    )
    .await;
    assert_eq!(none["result"]["cancelled"], 0);
    assert_eq!(
        code(
            &rpc(
                &mut c,
                10,
                "groups.stop",
                json!({"room_id": "nope", "cancel_id": "s"})
            )
            .await
        ),
        5116
    );
    assert_eq!(
        code(
            &rpc(
                &mut c,
                11,
                "groups.stop",
                json!({"room_id": "room-1", "cancel_id": "../x"})
            )
            .await
        ),
        5116
    );

    // The room works again after a stop.
    say_in(&mut c, 12, "room-1", "e2", "@coder third", "t3").await;
    let events = log_kinds(&mut c, "room-1", 9).await;
    assert!(
        events.iter().any(|e| e["kind"] == "message.member"),
        "{:?}",
        kinds(&events)
    );
}

#[tokio::test]
async fn stop_withdraws_a_pending_approval() {
    let (srv, mut c) = manual_room().await;
    say(&mut c, 3, "room-1", "e1", "@coder run it").await;
    let action = pending_action(&mut c, "room-1", "approval").await;
    let r = rpc(
        &mut c,
        4,
        "groups.stop",
        json!({"room_id": "room-1", "cancel_id": "s1"}),
    )
    .await;
    assert_eq!(r["result"]["cancelled"], 1, "{r}");
    let events = log_kinds(&mut c, "room-1", 3).await;
    assert!(
        events.iter().any(|e| e["kind"] == "turn.cancelled"),
        "{:?}",
        kinds(&events)
    );
    assert!(srv
        .daemon
        .execs()
        .iter()
        .all(|(_, tool, _)| tool != "shell_exec"));
    let st = state_of(&mut c, 5, "room-1").await;
    assert_eq!(st["driver_status"]["pending_actions"], json!([]));
    // The card is gone: answering it is refused.
    let late = rpc(&mut c, 6, "groups.approve", approve_params(&action, "once")).await;
    assert!(late["error"].is_object(), "{late}");
}

/// A message written before the server (re)started, that no member finished.
async fn unfinished_room(texts: &[(&str, &str)]) -> (Srv, Client) {
    let srv = start(vec![(
        "You are @coder",
        vec![text(&["back at it"]), text(&["again"])],
    )])
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    for (event_id, body) in texts {
        srv.state
            .store
            .append_room_event(
                "room-1",
                event_id,
                "message.user",
                json!({"kind": "user", "id": "me"}),
                json!({"text": body, "thread_id": "t1"}),
            )
            .await
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(30)).await;
    srv.state.sessions.rooms.mark_restart();
    (srv, c)
}

#[tokio::test]
async fn a_turn_the_server_never_finished_is_offered_for_retry_and_replayed() {
    let (srv, mut c) = unfinished_room(&[("user:u1", "@coder where were we")]).await;
    let action = pending_action(&mut c, "room-1", "retry").await;
    assert_eq!(
        (
            action["member_id"].as_str(),
            action["execution_generation"].as_i64()
        ),
        (Some("m2"), Some(1))
    );
    let st = state_of(&mut c, 4, "room-1").await;
    assert_eq!(st["driver_status"]["blocked"], true);
    assert_eq!(st["driver_status"]["counts"]["indeterminate"], 1);
    // Nobody was asked yet.
    assert!(srv.fake.requests().is_empty());

    let r = rpc(&mut c, 5, "groups.retry", json!({
        "room_id": "room-1", "task_id": action["task_id"], "member_id": "m2", "execution_generation": 1,
    })).await;
    let receipt = &r["result"]["task"];
    assert_eq!(r["result"]["retried"], true, "{r}");
    assert_eq!(
        (
            receipt["execution_generation"].as_i64(),
            receipt["status"].as_str()
        ),
        (Some(2), Some("queued"))
    );
    assert_eq!(receipt["task_id"], action["task_id"]);
    assert_eq!(receipt["thread_id"], "t1");

    // user + task.retried + reply + settled.
    let events = log_kinds(&mut c, "room-1", 4).await;
    let reply = events
        .iter()
        .find(|e| e["kind"] == "message.member")
        .unwrap();
    assert_eq!(reply["payload"]["text"], "back at it");
    assert_eq!(reply["payload"]["execution_generation"], 2);
    assert_eq!(reply["payload"]["discussion_event_id"], "user:u1");
    // The prompt is the one for the unfinished message.
    let asked = srv.fake.requests_for("You are @coder");
    assert!(neo_testkit::first_user_message(&asked[0]).contains("[User] @coder where were we"));
    // Done: nothing is offered any more, and retrying again finds nothing to retry.
    let st = state_of(&mut c, 6, "room-1").await;
    assert_eq!(st["driver_status"]["pending_actions"], json!([]));
    assert_eq!(st["driver_status"]["blocked"], false);
    let again = rpc(
        &mut c,
        7,
        "groups.retry",
        json!({"room_id": "room-1", "task_id": action["task_id"]}),
    )
    .await;
    assert_eq!(code(&again), 4001, "{again}");
}

#[tokio::test]
async fn a_retry_that_does_not_match_the_action_is_refused() {
    let (srv, mut c) = unfinished_room(&[("user:u1", "@coder where were we")]).await;
    let action = pending_action(&mut c, "room-1", "retry").await;
    for params in [
        json!({"room_id": "room-1", "task_id": action["task_id"], "execution_generation": 2}),
        json!({"room_id": "room-1", "task_id": action["task_id"], "member_id": "m1"}),
        json!({"room_id": "room-1", "task_id": "task:unknown"}),
    ] {
        let r = rpc(&mut c, 10, "groups.retry", params.clone()).await;
        assert_eq!(code(&r), 4001, "{params}: {r}");
    }
    assert_eq!(
        code(
            &rpc(
                &mut c,
                11,
                "groups.retry",
                json!({"room_id": "nope", "task_id": "t"})
            )
            .await
        ),
        5118
    );
    assert!(
        srv.fake.requests().is_empty(),
        "a refused retry must not call a model"
    );
}

#[tokio::test]
async fn stop_ends_the_offer_to_retry_what_came_before_it() {
    let (_srv, mut c) = unfinished_room(&[("user:u1", "@coder old one")]).await;
    pending_action(&mut c, "room-1", "retry").await;
    rpc(
        &mut c,
        4,
        "groups.stop",
        json!({"room_id": "room-1", "cancel_id": "s1"}),
    )
    .await;
    let st = state_of(&mut c, 5, "room-1").await;
    assert_eq!(st["driver_status"]["pending_actions"], json!([]));
    assert_eq!(st["driver_status"]["blocked"], false);
}

#[tokio::test]
async fn every_member_of_an_unanswered_message_to_everyone_can_be_retried() {
    let (_srv, mut c) = unfinished_room(&[("user:u1", "hello all")]).await;
    let st = state_of(&mut c, 3, "room-1").await;
    let retries: Vec<&Value> = st["driver_status"]["pending_actions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["kind"] == "retry")
        .collect();
    assert_eq!(retries.len(), 2, "{st}");
    let who: Vec<&str> = retries
        .iter()
        .filter_map(|a| a["member_id"].as_str())
        .collect();
    assert!(who.contains(&"m1") && who.contains(&"m2"), "{who:?}");
}

#[tokio::test]
async fn a_message_answered_before_the_restart_is_not_offered_again() {
    let srv = start(vec![("You are @coder", vec![text(&["done"])])]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    say(&mut c, 3, "room-1", "e1", "@coder hi").await;
    log_kinds(&mut c, "room-1", 3).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    srv.state.sessions.rooms.mark_restart();
    let st = state_of(&mut c, 4, "room-1").await;
    assert_eq!(st["driver_status"]["pending_actions"], json!([]));
    assert_eq!(st["driver_status"]["blocked"], false);
}

// ------------------------------------------------------------------ Limites et rétention

#[tokio::test]
async fn rooms_turned_off_disappear_from_the_app_but_stay_readable() {
    let srv = start_with(vec![], |c| c.rooms.enabled = true).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    drop(c);
    drop(srv);

    let srv = start_with(vec![], |c| c.rooms.enabled = false).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    let caps = rpc(&mut c, 2, "groups.capabilities", json!({})).await;
    assert_eq!(caps["result"]["driver"], false, "{caps}");
    let made = rpc(
        &mut c,
        3,
        "groups.create",
        json!({"room_id": "r", "name": "n", "members": members()}),
    )
    .await;
    assert_eq!(code(&made), 4123, "{made}");
    let sent = say(&mut c, 4, "room-1", "e1", "@coder hi").await;
    assert_eq!(code(&sent), 4123, "{sent}");
    // Reading still works.
    assert!(rpc(&mut c, 5, "groups.list", json!({})).await["error"].is_null());
}

#[tokio::test]
async fn a_room_takes_at_most_the_configured_number_of_members() {
    let srv = start_with(vec![], |c| c.rooms.max_members = 2).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    rpc(&mut c, 2, "profiles.create", json!({"name": "ops"})).await;
    let three = json!([
        {"member_id": "a", "profile": "default", "handle": "a"},
        {"member_id": "b", "profile": "coder", "handle": "b"},
        {"member_id": "c", "profile": "ops", "handle": "c"},
    ]);
    let r = rpc(
        &mut c,
        3,
        "groups.create",
        json!({"room_id": "r1", "name": "n", "members": three}),
    )
    .await;
    assert_eq!(code(&r), 4110, "{r}");
    assert!(
        r["error"]["message"].as_str().unwrap().contains("1 to 2"),
        "{r}"
    );
    let ok = rpc(
        &mut c,
        4,
        "groups.create",
        json!({"room_id": "r1", "name": "n", "members": members()}),
    )
    .await;
    assert!(ok["error"].is_null(), "{ok}");
}

#[tokio::test]
async fn a_room_refuses_messages_beyond_its_waiting_limit() {
    let fake = neo_testkit::FakeLlm::start_with_delay(
        vec![text(&["a", "b", "c", "d"]), text(&["x"])],
        Duration::from_millis(800),
    );
    let srv = start_in_with(tempfile::tempdir().unwrap(), fake, |c| {
        c.rooms.max_pending_per_room = 1
    })
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(
        &mut c,
        "room-1",
        json!([{"member_id": "m2", "profile": "coder", "handle": "coder"}]),
    )
    .await;
    let first = say_in(&mut c, 3, "room-1", "e0", "@coder one", "t1").await;
    assert!(first["error"].is_null(), "{first}");
    let second = say_in(&mut c, 4, "room-1", "e1", "@coder two", "t2").await;
    assert_eq!(code(&second), 4111, "{second}");
    assert_eq!(second["error"]["data"]["admitted"], false);
    // Refused means not written: the log holds the first message only (until its reply).
    let events = log_kinds(&mut c, "room-1", 3).await;
    assert_eq!(
        events
            .iter()
            .filter(|e| e["kind"] == "message.user")
            .count(),
        1
    );
    // Once the room is free again a message is taken.
    let third = say_in(&mut c, 5, "room-1", "e2", "@coder three", "t3").await;
    assert!(third["error"].is_null(), "{third}");
}

#[tokio::test]
async fn a_discussion_stops_after_the_configured_rounds() {
    let again = |who: &str| {
        (0..6)
            .map(|_| text(&[&format!("@{who} again")]))
            .collect::<Vec<_>>()
    };
    let srv = start_with(
        vec![
            ("You are @coder", again("default")),
            ("You are @default", again("coder")),
        ],
        |c| c.rooms.max_rounds = 1,
    )
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    say(&mut c, 3, "room-1", "e1", "@coder start").await;
    log_kinds(&mut c, "room-1", 3).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let events = log_kinds(&mut c, "room-1", 3).await;
    assert_eq!(
        events
            .iter()
            .filter(|e| e["kind"] == "message.member")
            .count(),
        1,
        "{:?}",
        kinds(&events)
    );
    assert_eq!(srv.fake.requests().len(), 1);
    let st = state_of(&mut c, 9, "room-1").await;
    assert_eq!(st["driver_status"]["max_rounds"], 1);
}

#[tokio::test]
async fn a_discussion_never_runs_more_member_turns_than_the_configured_cap() {
    let srv = start_with(
        vec![
            ("You are @default", vec![text(&["d"])]),
            ("You are @coder", vec![text(&["c"])]),
            ("You are @ops", vec![text(&["o"])]),
        ],
        |c| c.rooms.max_member_messages = 2,
    )
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    rpc(&mut c, 2, "profiles.create", json!({"name": "ops"})).await;
    let three = json!([
        {"member_id": "a", "profile": "default", "handle": "default"},
        {"member_id": "b", "profile": "coder", "handle": "coder"},
        {"member_id": "c", "profile": "ops", "handle": "ops"},
    ]);
    room(&mut c, "room-1", three).await;
    say(&mut c, 3, "room-1", "e1", "hello all").await;
    // user + 2 x (member + settled).
    log_kinds(&mut c, "room-1", 5).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let events = log_kinds(&mut c, "room-1", 5).await;
    assert_eq!(
        events
            .iter()
            .filter(|e| e["kind"] == "message.member")
            .count(),
        2,
        "{:?}",
        kinds(&events)
    );
    assert_eq!(srv.fake.requests().len(), 2);
}

#[tokio::test]
async fn the_configured_number_of_turns_run_at_once_and_the_rest_wait() {
    let fake = neo_testkit::FakeLlm::start_with_delay(
        vec![text(&["a", "b", "c", "d"]), text(&["w", "x", "y", "z"])],
        Duration::from_millis(250),
    );
    let srv = start_in_with(tempfile::tempdir().unwrap(), fake, |c| {
        c.rooms.max_concurrent_turns = 1
    })
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    say(&mut c, 3, "room-1", "e1", "hello both").await;
    let (mut max_running, mut saw_queued) = (0, false);
    for i in 0..80 {
        let st = state_of(&mut c, 20 + i, "room-1").await;
        let counts = &st["driver_status"]["counts"];
        max_running = max_running.max(counts["running"].as_i64().unwrap_or(0));
        saw_queued |= counts["queued"].as_i64().unwrap_or(0) >= 1;
        if st["driver_status"]["working"] == false && max_running > 0 && i > 5 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(max_running, 1, "only one turn at a time");
    assert!(saw_queued, "the other member was never seen waiting");
    // user + 2 x (member + settled): both still got to answer.
    let events = log_kinds(&mut c, "room-1", 5).await;
    assert_eq!(
        events
            .iter()
            .filter(|e| e["kind"] == "message.member")
            .count(),
        2
    );
}

#[tokio::test]
async fn the_daily_turn_limit_ends_in_a_visible_note() {
    let srv = start_with(
        vec![(
            "You are @coder",
            vec![text(&["one"]), text(&["two"]), text(&["three"])],
        )],
        |c| c.rooms.max_turns_per_day = 2,
    )
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(
        &mut c,
        "solo",
        json!([{"member_id": "m2", "profile": "coder", "handle": "coder"}]),
    )
    .await;
    for (i, n) in [("e1", 3), ("e2", 4)] {
        say(&mut c, n, "solo", i, "@coder go").await;
        log_kinds(&mut c, "solo", if i == "e1" { 3 } else { 6 }).await;
    }
    say(&mut c, 5, "solo", "e3", "@coder go").await;
    // The third message, then the note that says why nobody answered it.
    let events = log_kinds(&mut c, "solo", 8).await;
    let failed = events.last().unwrap();
    assert_eq!(failed["kind"], "turn.failed", "{:?}", kinds(&events));
    assert!(
        failed["payload"]["error"]
            .as_str()
            .unwrap()
            .contains("rooms.max_turns_per_day"),
        "{failed}"
    );
    // The model was asked twice, not three times.
    assert_eq!(srv.fake.requests().len(), 2);
}

#[tokio::test]
async fn disbanding_a_room_deletes_its_members_hidden_sessions() {
    let srv = start(vec![("You are @coder", vec![text(&["hi"])])]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    room(
        &mut c,
        "room-2",
        json!([{"member_id": "m2", "profile": "coder", "handle": "coder"}]),
    )
    .await;
    say(&mut c, 3, "room-1", "e1", "@coder hello").await;
    log_kinds(&mut c, "room-1", 3).await;
    let held = srv
        .state
        .store
        .sessions_titled(Some("coder"), "Group: room-1", true, 5)
        .await
        .unwrap();
    assert_eq!(held.len(), 1);
    // A session of ANOTHER room (or any other session) is left alone.
    let other = srv
        .state
        .store
        .sessions_titled_with_prefix("Group: ")
        .await
        .unwrap()
        .len();
    assert_eq!(other, 1);

    rpc(&mut c, 4, "groups.disband", json!({"room_id": "room-1"})).await;
    let mut gone = false;
    for _ in 0..100 {
        if srv
            .state
            .store
            .sessions_titled(Some("coder"), "Group: room-1", true, 5)
            .await
            .unwrap()
            .is_empty()
        {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone, "the hidden session of the disbanded room was kept");
}

#[tokio::test]
async fn hidden_sessions_of_rooms_that_no_longer_exist_are_swept_once() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "live", members()).await;
    // Two hidden member sessions: one for a room that exists, one for a room that never did.
    for room_id in ["live", "ghost"] {
        let rec = srv
            .state
            .sessions
            .new_session(Some("coder"), None, None)
            .await
            .unwrap();
        srv.state
            .store
            .update_session_flags(
                &rec.id,
                neo_store::SessionPatch {
                    title: Some(Some(format!("Group: {room_id}"))),
                    hidden: Some(true),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
    }
    rpc(&mut c, 5, "groups.list", json!({})).await;
    for _ in 0..100 {
        if srv
            .state
            .store
            .sessions_titled(Some("coder"), "Group: ghost", true, 5)
            .await
            .unwrap()
            .is_empty()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(srv
        .state
        .store
        .sessions_titled(Some("coder"), "Group: ghost", true, 5)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        srv.state
            .store
            .sessions_titled(Some("coder"), "Group: live", true, 5)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn continue_gives_a_paused_discussion_one_more_budget_and_only_when_it_is_paused() {
    let again = |who: &str| {
        (0..12)
            .map(|_| text(&[&format!("@{who} again")]))
            .collect::<Vec<_>>()
    };
    let srv = start_with(
        vec![
            ("You are @coder", again("default")),
            ("You are @default", again("coder")),
        ],
        |c| {
            c.rooms.max_rounds = 3;
            c.rooms.max_member_messages = 10;
        },
    )
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    // Nothing is paused yet: a Continue on an unknown or running discussion is refused.
    let r = rpc(
        &mut c,
        2,
        "groups.continue",
        json!({"room_id": "room-1", "discussion_event_id": "e1"}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4128, "{r}");
    say(&mut c, 3, "room-1", "e1", "@coder start").await;
    let events = log_kinds(&mut c, "room-1", 8).await;
    let paused = events
        .iter()
        .find(|e| e["kind"] == "room.activity")
        .expect("the cap is written in the log");
    assert_eq!(paused["payload"]["status"], "bounded");
    let discussion = paused["payload"]["discussion_event_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = rpc(
        &mut c,
        4,
        "groups.continue",
        json!({"room_id": "room-1", "discussion_event_id": discussion}),
    )
    .await;
    assert_eq!(r["result"]["continued"], true, "{r}");
    assert_eq!(r["result"]["event"]["kind"], "room.continued");
    assert_eq!(r["result"]["event"]["payload"]["grant"], 1);
    // Three more rounds, numbered after the first three.
    let events = log_kinds(&mut c, "room-1", 16).await;
    let rounds: Vec<i64> = events
        .iter()
        .filter(|e| e["kind"] == "message.member")
        .filter_map(|e| e["payload"]["round_index"].as_i64())
        .collect();
    assert_eq!(rounds, [0, 1, 2, 3, 4, 5], "{events:?}");
}

#[tokio::test]
async fn a_room_created_from_a_shared_workspace_seats_its_profiles_and_is_linked_to_it() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    let r = rpc(
        &mut c,
        2,
        "workspaces.shared.create",
        json!({"profile": "coder", "name": "proj"}),
    )
    .await;
    assert!(r["error"].is_null(), "{r}");
    let r = rpc(
        &mut c,
        3,
        "workspaces.shared.invite",
        json!({"profile": "coder", "name": "proj", "member": "default", "mode": "rw"}),
    )
    .await;
    assert!(r["error"].is_null(), "{r}");
    // A profile outside the workspace cannot make a room from it.
    let r = rpc(&mut c, 4, "profiles.create", json!({"name": "stranger"})).await;
    assert!(r["error"].is_null(), "{r}");
    let r = rpc(
        &mut c,
        5,
        "groups.create",
        json!({"room_id": "r0", "name": "Nope", "workspace": "proj", "profile": "stranger"}),
    )
    .await;
    assert!(!r["error"].is_null(), "{r}");
    // The owner creates it: members come from the workspace.
    let r = rpc(
        &mut c,
        6,
        "groups.create",
        json!({"room_id": "r1", "name": "Proj", "workspace": "proj", "profile": "coder"}),
    )
    .await;
    assert!(r["error"].is_null(), "{r}");
    assert_eq!(r["result"]["room"]["workspace"], "proj");
    let profiles: Vec<&str> = r["result"]["room"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["profile"].as_str())
        .collect();
    assert_eq!(profiles, ["coder", "default"]);
    // Listed and read back with its workspace.
    let r = rpc(&mut c, 7, "groups.list", json!({})).await;
    assert_eq!(r["result"]["rooms"][0]["workspace"], "proj");
    let r = rpc(&mut c, 8, "groups.state", json!({"room_id": "r1"})).await;
    assert_eq!(r["result"]["room"]["workspace"], "proj");
    // Unknown workspace: refused.
    let r = rpc(
        &mut c,
        9,
        "groups.create",
        json!({"room_id": "r2", "name": "X", "workspace": "ghost", "profile": "coder"}),
    )
    .await;
    assert!(!r["error"].is_null(), "{r}");
}

#[tokio::test]
async fn a_room_applies_its_effort_and_fast_mode_to_its_members_sessions() {
    use neo_store::SessionId;
    let srv = start(vec![(
        "You are @coder",
        vec![text(&["hi"]), text(&["again"])],
    )])
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    // Nothing chosen: members keep their defaults.
    let r = rpc(&mut c, 3, "groups.state", json!({"room_id": "room-1"})).await;
    assert_eq!(r["result"]["room"]["settings"]["effort"], "none");
    assert_eq!(r["result"]["room"]["settings"]["fast"], false);
    // Bad values are refused; only the keys sent change.
    for bad in [
        json!({"effort": "turbo"}),
        json!({"fast": "maybe"}),
        json!({"approval_mode": "yolo"}),
    ] {
        let mut params = bad.clone();
        params["room_id"] = json!("room-1");
        let r = rpc(&mut c, 4, "groups.settings", params).await;
        assert!(!r["error"].is_null(), "{bad}: {r}");
    }
    let r = rpc(
        &mut c,
        5,
        "groups.settings",
        json!({"room_id": "room-1", "effort": "high", "fast": true, "approval_mode": "off"}),
    )
    .await;
    let st = &r["result"]["settings"];
    assert_eq!(
        (&st["effort"], &st["fast"], &st["approval_mode"]),
        (&json!("high"), &json!(true), &json!("off"))
    );
    let r = rpc(
        &mut c,
        6,
        "groups.settings",
        json!({"room_id": "room-1", "effort": "low"}),
    )
    .await;
    let st = &r["result"]["settings"];
    assert_eq!(
        (&st["effort"], &st["fast"], &st["approval_mode"]),
        (&json!("low"), &json!(true), &json!("off"))
    );
    let r = rpc(&mut c, 7, "groups.state", json!({"room_id": "room-1"})).await;
    assert_eq!(r["result"]["room"]["settings"]["effort"], "low");
    // A member's turn applies them to its hidden session.
    say(&mut c, 8, "room-1", "e1", "@coder hello").await;
    log_kinds(&mut c, "room-1", 3).await;
    let held = srv
        .state
        .store
        .sessions_titled(Some("coder"), "Group: room-1", true, 5)
        .await
        .unwrap();
    let id = SessionId(held[0].id.0.clone());
    assert_eq!(
        srv.state
            .store
            .session_reasoning_effort(&id)
            .await
            .unwrap()
            .as_deref(),
        Some("low")
    );
    assert!(srv.state.store.session_fast(&id).await.unwrap());
    // Back to the defaults: a removed setting is removed from the session too.
    rpc(
        &mut c,
        9,
        "groups.settings",
        json!({"room_id": "room-1", "effort": "none", "fast": false}),
    )
    .await;
    say(&mut c, 10, "room-1", "e2", "@coder again").await;
    log_kinds(&mut c, "room-1", 6).await;
    assert_eq!(
        srv.state.store.session_reasoning_effort(&id).await.unwrap(),
        None
    );
    assert!(!srv.state.store.session_fast(&id).await.unwrap());
}

#[tokio::test]
async fn a_room_chooses_its_own_discussion_length_within_the_allowed_range() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    let r = rpc(&mut c, 3, "groups.state", json!({"room_id": "room-1"})).await;
    let st = &r["result"]["room"]["settings"];
    // The server's defaults, announced so a client can tell "default" from a choice.
    assert_eq!(
        (&st["rounds"], &st["member_messages"]),
        (&json!(6), &json!(30))
    );
    assert_eq!(r["result"]["driver_status"]["max_rounds"], 6);
    for bad in [
        json!({"rounds": 21}),
        json!({"member_messages": 101}),
        json!({"rounds": "many"}),
        json!({"rounds": -1}),
    ] {
        let mut p = bad.clone();
        p["room_id"] = json!("room-1");
        let r = rpc(&mut c, 4, "groups.settings", p).await;
        assert!(!r["error"].is_null(), "{bad}: {r}");
    }
    let r = rpc(
        &mut c,
        5,
        "groups.settings",
        json!({"room_id": "room-1", "rounds": 12, "member_messages": 60}),
    )
    .await;
    assert_eq!(
        (
            &r["result"]["settings"]["rounds"],
            &r["result"]["settings"]["member_messages"]
        ),
        (&json!(12), &json!(60))
    );
    let r = rpc(&mut c, 6, "groups.state", json!({"room_id": "room-1"})).await;
    assert_eq!(r["result"]["driver_status"]["max_rounds"], 12);
    // Back to the server's defaults.
    let r = rpc(
        &mut c,
        7,
        "groups.settings",
        json!({"room_id": "room-1", "rounds": null, "member_messages": 0}),
    )
    .await;
    assert_eq!(
        (
            &r["result"]["settings"]["rounds"],
            &r["result"]["settings"]["member_messages"]
        ),
        (&json!(6), &json!(30))
    );
}

#[tokio::test]
async fn an_open_room_has_no_cap_on_turns_and_a_time_limit_ends_a_discussion() {
    let again = |who: &str| {
        (0..6)
            .map(|_| text(&[&format!("@{who} again")]))
            .collect::<Vec<_>>()
    };
    let srv = start_with(
        vec![
            ("You are @coder", again("default")),
            ("You are @default", again("coder")),
        ],
        |c| {
            c.rooms.max_rounds = 2;
            c.rooms.max_member_messages = 4;
        },
    )
    .await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    let r = rpc(
        &mut c,
        3,
        "groups.settings",
        json!({"room_id": "room-1", "open": true}),
    )
    .await;
    assert_eq!(r["result"]["settings"]["open"], true);
    assert!(r["result"]["settings"]["duration_s"].is_null());
    say(&mut c, 4, "room-1", "e1", "@coder start").await;
    // Far past the server's cap of 4 member turns (12 replies are scripted, then the model fails).
    let mut members_said = 0;
    for _ in 0..200 {
        let r = rpc(
            &mut c,
            5,
            "groups.log",
            json!({"room_id": "room-1", "since_seq": 0, "limit": 100}),
        )
        .await;
        members_said = r["result"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "message.member")
            .count();
        if members_said > 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        members_said > 4,
        "an open room was capped at {members_said} member turns"
    );
    // Bad time limits are refused; a good one is kept and read back.
    let r = rpc(
        &mut c,
        6,
        "groups.settings",
        json!({"room_id": "room-1", "duration_s": 99999999}),
    )
    .await;
    assert!(!r["error"].is_null(), "{r}");
    let r = rpc(
        &mut c,
        7,
        "groups.settings",
        json!({"room_id": "room-1", "duration_s": 3600}),
    )
    .await;
    assert_eq!(r["result"]["settings"]["duration_s"], 3600);
    let r = rpc(
        &mut c,
        8,
        "groups.settings",
        json!({"room_id": "room-1", "duration_s": null, "open": false}),
    )
    .await;
    assert!(r["result"]["settings"]["duration_s"].is_null());
    assert_eq!(r["result"]["settings"]["open"], false);
}

#[tokio::test]
async fn a_discussion_in_an_open_room_stops_at_its_time_limit() {
    // One turn takes ~250 ms: a 1 s limit stops a discussion that would otherwise go on.
    let script: Vec<_> = (0..40)
        .map(|i| {
            text(&[if i % 2 == 0 {
                "@default again"
            } else {
                "@coder again"
            }])
        })
        .collect();
    let fake = neo_testkit::FakeLlm::start_with_delay(script, Duration::from_millis(250));
    let srv = start_in_with(tempfile::tempdir().unwrap(), fake, |_| {}).await;
    let mut c = connect(&srv).await;
    with_coder(&mut c).await;
    room(&mut c, "room-1", members()).await;
    rpc(
        &mut c,
        3,
        "groups.settings",
        json!({"room_id": "room-1", "open": true, "duration_s": 1}),
    )
    .await;
    say(&mut c, 4, "room-1", "e1", "@coder start").await;
    let mut bounded = None;
    for _ in 0..200 {
        let r = rpc(
            &mut c,
            5,
            "groups.log",
            json!({"room_id": "room-1", "since_seq": 0, "limit": 100}),
        )
        .await;
        bounded = r["result"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["kind"] == "room.activity" && e["payload"]["status"] == "bounded")
            .cloned();
        if bounded.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let bounded = bounded.expect("the discussion never stopped at its time limit");
    assert_eq!(bounded["payload"]["reason"], "duration");
}
