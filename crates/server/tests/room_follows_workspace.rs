//! Un salon relié à un espace partagé en suit les membres : un agent invité y entre, un agent exclu en sort.
//! Un salon dont les membres ont été choisis à la main n'est pas touché.
#![cfg(unix)]

mod support;

use serde_json::{json, Value};
use support::*;

fn ok(r: &Value) -> &Value {
    assert!(r["error"].is_null(), "{r}");
    &r["result"]
}

async fn profiles(c: &mut Client, id: i64, room: &str) -> Vec<String> {
    let r = call(c, id, "groups.state", json!({"room_id": room})).await;
    let mut v: Vec<String> = ok(&r)["room"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["profile"].as_str().unwrap().to_owned())
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn a_room_follows_the_members_of_its_workspace() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    for (i, n) in ["coder", "writer"].iter().enumerate() {
        ok(&call(&mut c, 1 + i as i64, "profiles.create", json!({"name": n})).await);
    }
    ok(&call(
        &mut c,
        5,
        "workspaces.shared.create",
        json!({"profile": "default", "name": "equipe"}),
    )
    .await);
    ok(&call(
        &mut c,
        6,
        "workspaces.shared.invite",
        json!({"profile": "default", "name": "equipe", "member": "coder", "mode": "rw"}),
    )
    .await);

    // Created from the workspace: members are its owner and its invited agents.
    ok(&call(
        &mut c,
        7,
        "groups.create",
        json!({"room_id": "suivi", "name": "Suivi", "workspace": "equipe"}),
    )
    .await);
    // Created from the workspace with a hand-picked subset: it does not follow.
    ok(&call(
        &mut c,
        8,
        "groups.create",
        json!({
            "room_id": "manuel", "name": "Manuel", "workspace": "equipe",
            "members": [{"member_id": "a", "profile": "default", "handle": "a"}]
        }),
    )
    .await);
    assert_eq!(profiles(&mut c, 9, "suivi").await, ["coder", "default"]);

    // An invitation brings the agent into the room.
    ok(&call(
        &mut c,
        10,
        "workspaces.shared.invite",
        json!({"profile": "default", "name": "equipe", "member": "writer", "mode": "ro"}),
    )
    .await);
    assert_eq!(
        profiles(&mut c, 11, "suivi").await,
        ["coder", "default", "writer"]
    );
    assert_eq!(profiles(&mut c, 12, "manuel").await, ["default"]);

    // An exclusion takes it out; the others keep their handles.
    ok(&call(
        &mut c,
        13,
        "workspaces.shared.kick",
        json!({"profile": "default", "name": "equipe", "member": "coder"}),
    )
    .await);
    assert_eq!(profiles(&mut c, 14, "suivi").await, ["default", "writer"]);

    // A member that leaves on its own goes out too.
    ok(&call(
        &mut c,
        15,
        "workspaces.shared.leave",
        json!({"profile": "writer", "name": "equipe"}),
    )
    .await);
    assert_eq!(profiles(&mut c, 16, "suivi").await, ["default"]);
}
