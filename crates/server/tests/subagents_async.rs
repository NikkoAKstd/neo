//! Délégation avancée (tâches consultables par identifiant, sorties structurées,
//! reprise après redémarrage). Modèle factice.
#![cfg(unix)]

mod support;

use std::time::Duration;

use neo_server::subagents::structured::{check_schema, extract_json, validate};
use serde_json::{json, Value};
use support::*;

fn tool_result_of(req: &Value, name: &str) -> Option<Value> {
    req["messages"].as_array()?.iter().rev().find_map(|m| {
        (m["role"] == "tool" && m["content"].as_str().is_some_and(|c| c.contains(name)))
            .then(|| serde_json::from_str(m["content"].as_str().unwrap()).ok())
            .flatten()
    })
}

// ------------------------------------------------------------------ schéma

#[test]
fn simple_schemas_are_accepted_and_hostile_ones_refused() {
    let ok = json!({"type":"object","required":["a"],"properties":{"a":{"type":"integer","minimum":1},"b":{"type":"array","items":{"type":"string"}}}});
    assert!(check_schema(&ok).is_ok());
    for bad in [
        json!({"type":"object","properties":{"a":{"$ref":"#/x"}}}),
        json!({"type":"nope"}),
        json!({"properties":{}}),
        json!({"type":"object","required":["zzz"]}),
        json!({"type":"string","enum":[]}),
        json!({"type":"string","enum":[{"a":1}]}),
        json!({"type":"string","pattern":".*"}),
        json!("string"),
        json!({"type":"object","properties":{"a":{"type":"object","properties":{"b":{"type":"object","properties":{"c":{"type":"object","properties":{"d":{"type":"object","properties":{"e":{"type":"string"}}}}}}}}}}}),
        json!({"type":"string","description":"x".repeat(5000)}),
    ] {
        assert!(check_schema(&bad).is_err(), "{bad}");
    }
    let many: serde_json::Map<String, Value> = (0..40)
        .map(|i| (format!("p{i}"), json!({"type":"string"})))
        .collect();
    assert!(check_schema(&json!({"type":"object","properties":many})).is_err());
}

#[test]
fn validation_checks_types_required_enums_items_and_bounds() {
    let s = json!({"type":"object","required":["name","n"],"additionalProperties":false,
        "properties":{"name":{"type":"string","minLength":2,"maxLength":5},"n":{"type":"integer","minimum":0,"maximum":10},
        "k":{"type":"string","enum":["a","b"]},"xs":{"type":"array","maxItems":2,"items":{"type":"number"}}}});
    assert!(validate(&s, &json!({"name":"ab","n":3,"k":"a","xs":[1.5,2]})).is_ok());
    for bad in [
        json!({"name":"ab"}),
        json!({"name":"a","n":1}),
        json!({"name":"abcdef","n":1}),
        json!({"name":"ab","n":11}),
        json!({"name":"ab","n":1.5}),
        json!({"name":"ab","n":1,"k":"c"}),
        json!({"name":"ab","n":1,"xs":[1,2,3]}),
        json!({"name":"ab","n":1,"xs":["x"]}),
        json!({"name":"ab","n":1,"extra":1}),
        json!([1]),
    ] {
        assert!(validate(&s, &bad).is_err(), "{bad}");
    }
    // Le message cite le chemin, jamais la valeur.
    let e = validate(&s, &json!({"name":"ab","n":"SECRET-VALUE"})).unwrap_err();
    assert!(e.contains("$.n") && !e.contains("SECRET"), "{e}");
}

#[test]
fn json_is_extracted_from_fenced_or_surrounded_replies() {
    assert_eq!(extract_json("{\"a\":1}"), Some(json!({"a":1})));
    assert_eq!(
        extract_json("```json\n{\"a\":1}\n```"),
        Some(json!({"a":1}))
    );
    assert_eq!(
        extract_json("Here you go: {\"a\":1} done"),
        Some(json!({"a":1}))
    );
    assert_eq!(extract_json("[1,2]"), Some(json!([1, 2])));
    assert_eq!(extract_json("no json here"), None);
    assert_eq!(extract_json("{broken"), None);
}

// ------------------------------------------------------------------ bout en bout

#[tokio::test]
async fn structured_output_is_validated_stored_and_delivered() {
    let schema =
        json!({"type":"object","required":["files"],"properties":{"files":{"type":"integer"}}});
    let srv = start(vec![
        ("count files", vec![text("{\"files\": 3}")]),
        ("bad shape", vec![text("I found three files.")]),
        (
            "go",
            vec![
                delegate(json!([{"goal":"count files","output_schema":schema},{"goal":"bad shape","output_schema":schema}])),
                text("Dispatched."),
                text("All done."),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let r = tool_result(&frames);
    let ids: Vec<String> = r["subagent_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    read_until(&mut c, |f| is_event(f, "message.complete")).await;
    // Le schéma est dans le prompt du sous-agent.
    let child = srv.fake.requests_for("count files");
    assert!(
        user_messages(&child[0])[0].contains("JSON schema"),
        "{:?}",
        user_messages(&child[0])
    );
    // Le parent reçoit le JSON validé, ou la raison de son absence.
    let parent = srv.fake.requests_for("go");
    let delivered = user_messages(&parent[2]).join("\n");
    assert!(
        delivered.contains("Structured result (validated JSON):\n{\"files\":3}"),
        "{delivered}"
    );
    assert!(
        delivered.contains("Structured result: none (the reply holds no JSON value)"),
        "{delivered}"
    );
    // L'état durable, par identifiant (RPC).
    let a = call(
        &mut c,
        10,
        "subagent.result",
        json!({"session_id": rt, "subagent_id": ids[0]}),
    )
    .await;
    assert_eq!(a["result"]["found"], true, "{a}");
    assert_eq!(a["result"]["task"]["status"], "completed");
    assert_eq!(a["result"]["task"]["structured"], json!({"files": 3}));
    let b = call(
        &mut c,
        11,
        "subagent.wait",
        json!({"session_id": rt, "subagent_id": ids[1], "timeout_s": 2}),
    )
    .await;
    assert_eq!(b["result"]["task"]["structured"], Value::Null);
    assert!(b["result"]["task"]["structured_error"]
        .as_str()
        .unwrap()
        .contains("no JSON"));
    let all = call(&mut c, 12, "subagent.tasks", json!({"session_id": rt})).await;
    assert_eq!(all["result"]["tasks"].as_array().unwrap().len(), 2);
    // Un identifiant inconnu ou d'une autre session : found:false.
    let u = call(
        &mut c,
        13,
        "subagent.result",
        json!({"session_id": rt, "subagent_id": "sa-0-deadbeef"}),
    )
    .await;
    assert_eq!(u["result"]["found"], false);
    let (rt2, _) = create(&mut c).await;
    let o = call(
        &mut c,
        14,
        "subagent.result",
        json!({"session_id": rt2, "subagent_id": ids[0]}),
    )
    .await;
    assert_eq!(
        o["result"]["found"], false,
        "another session's task does not exist"
    );
    let m = call(&mut c, 15, "subagent.result", json!({"session_id": rt})).await;
    assert!(m["error"].is_object(), "subagent_id is required");
}

#[tokio::test]
async fn a_bad_output_schema_is_a_tool_error_and_starts_nothing() {
    let srv = start(vec![(
        "go",
        vec![
            delegate(json!([{"goal":"x","output_schema":{"type":"object","properties":{"a":{"$ref":"#"}}}}])),
            text("Failed."),
        ],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let tr = find(&frames, |f| is_event(f, "tool.complete"));
    assert!(tr.to_string().contains("unsupported keyword"), "{tr}");
    assert!(srv.subagents().list(&stored).is_empty());
}

#[tokio::test]
async fn the_parent_polls_its_tasks_with_the_tool_actions() {
    let srv = start(vec![
        ("child P", vec![text("P done")]),
        (
            "go",
            vec![
                delegate(json!([{"goal":"child P"}])),
                text("Dispatched."),
                tool_call("c2", "delegate_task", json!({"action":"status"})),
                text("Polled."),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit(&mut c, &rt).await;
    read_until(&mut c, |f| is_event(f, "message.complete")).await;
    let parent = srv.fake.requests_for("go");
    let last = parent.last().unwrap();
    let st = tool_result_of(last, "tasks").expect("status result");
    assert_eq!(st["tasks"][0]["status"], "completed", "{st}");
    assert_eq!(st["tasks"][0]["summary"], "P done");
}

#[tokio::test]
async fn tasks_left_running_by_a_previous_process_are_interrupted_not_restarted() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    // La ligne laissée par le processus précédent (ce processus n'a encore rien consulté).
    srv.state
        .store
        .subagent_task_start(neo_store::SubagentTaskRow {
            id: "sa-0-aaaaaaaa".into(),
            parent: stored.clone(),
            delegation_id: "deleg_old".into(),
            task_index: 0,
            goal: "old goal".into(),
            status: "running".into(),
            started_at: 0,
            ended_at: None,
            summary: String::new(),
            schema: None,
            structured: None,
            structured_error: None,
            tool_count: 0,
        })
        .await
        .unwrap();
    let r = call(
        &mut c,
        3,
        "subagent.result",
        json!({"session_id": rt, "subagent_id": "sa-0-aaaaaaaa"}),
    )
    .await;
    let t = &r["result"]["task"];
    assert_eq!(t["status"], "interrupted", "{r}");
    assert!(t["summary"].as_str().unwrap().contains("not restarted"));
    assert!(
        srv.subagents().list(&stored).is_empty(),
        "nothing was relaunched"
    );
    assert!(srv.fake.requests().is_empty(), "the model was never called");
    // Une tâche lancée ensuite n'est pas touchée par la reprise (déjà faite une fois).
    let w = call(
        &mut c,
        4,
        "subagent.wait",
        json!({"session_id": rt, "subagent_id": "sa-0-aaaaaaaa", "timeout_s": 1}),
    )
    .await;
    assert_eq!(w["result"]["task"]["status"], "interrupted");
    let _ = Duration::from_secs(0);
}

#[tokio::test]
async fn continue_starts_a_new_subagent_that_knows_what_a_finished_one_did() {
    let srv = start(vec![
        (
            "go",
            vec![
                tool_call(
                    "c1",
                    "delegate_task",
                    json!({"action": "continue", "subagent_id": "sa-0-bbbbbbbb", "message": "next step"}),
                ),
                text("Dispatched."),
                tool_call(
                    "c2",
                    "delegate_task",
                    json!({"action": "continue", "subagent_id": "sa-0-running0", "message": "x"}),
                ),
                text("Refused."),
            ],
        ),
        ("next step", vec![text("second part done")]),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    for (id, status, summary) in [
        (
            "sa-0-bbbbbbbb",
            "completed",
            "the first part is written in a.txt",
        ),
        ("sa-0-running0", "running", ""),
    ] {
        srv.state
            .store
            .subagent_task_start(neo_store::SubagentTaskRow {
                id: id.into(),
                parent: stored.clone(),
                delegation_id: "deleg_old".into(),
                task_index: 0,
                goal: "write the first part".into(),
                status: status.into(),
                started_at: 0,
                ended_at: None,
                summary: summary.into(),
                schema: None,
                structured: None,
                structured_error: None,
                tool_count: 0,
            })
            .await
            .unwrap();
    }
    srv.state
        .store
        .subagent_task_finish(
            "sa-0-bbbbbbbb",
            "completed",
            "the first part is written in a.txt",
            None,
            None,
            3,
        )
        .await
        .unwrap();
    submit(&mut c, &rt).await;
    read_until(&mut c, |f| is_event(f, "message.complete")).await;
    // The new child was given the finished one's goal and result as its context.
    let asked = srv.fake.requests_for("next step");
    assert!(!asked.is_empty());
    let prompt = serde_json::to_string(&asked[0]).unwrap();
    assert!(
        prompt.contains("the first part is written in a.txt")
            && prompt.contains("write the first part"),
        "{prompt}"
    );
}

/// Un sous-agent coupé par un redémarrage repart de son propre historique, avec ses réglages, et
/// l'appel resté sans réponse reçoit un résultat « interrompu ».
#[tokio::test]
async fn an_interrupted_subagent_is_resumed_from_its_own_history() {
    let srv = start(vec![
        (
            "go",
            vec![
                tool_call(
                    "c1",
                    "delegate_task",
                    json!({"action": "continue", "subagent_id": "sa-0-cccccccc"}),
                ),
                text("Resumed."),
                text("Delivered."),
            ],
        ),
        ("long job", vec![text("job finished")]),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let store = &srv.state.store;
    store
        .subagent_task_start(neo_store::SubagentTaskRow {
            id: "sa-0-cccccccc".into(),
            parent: stored.clone(),
            delegation_id: "deleg_old".into(),
            task_index: 0,
            goal: "long job".into(),
            status: "running".into(),
            started_at: 0,
            ended_at: None,
            summary: String::new(),
            schema: None,
            structured: None,
            structured_error: None,
            tool_count: 2,
        })
        .await
        .unwrap();
    let calls = json!([
        {"id": "k1", "type": "function", "function": {"name": "read_file", "arguments": "{}"}},
        {"id": "k2", "type": "function", "function": {"name": "read_file", "arguments": "{}"}},
    ])
    .to_string();
    for (seq, m) in [
        json!({"toolsets": ["file"], "agent": null}),
        json!({"role": "user", "content": "long job"}),
        json!({"role": "assistant", "content": "reading", "tool_calls_json": calls}),
        json!({"role": "tool", "content": "first file read", "tool_call_id": "k1"}),
    ]
    .iter()
    .enumerate()
    {
        store
            .subagent_history_push("sa-0-cccccccc", seq as i64, m.to_string())
            .await
            .unwrap();
    }
    submit(&mut c, &rt).await;
    read_until(&mut c, |f| is_event(f, "message.complete")).await;
    let asked = srv.fake.requests_for("long job");
    let m = asked[0]["messages"].as_array().unwrap();
    let tool_of = |id: &str| {
        m.iter()
            .find(|x| x["tool_call_id"] == id)
            .map(|x| x["content"].as_str().unwrap_or("").to_owned())
    };
    assert_eq!(tool_of("k1").as_deref(), Some("first file read"), "{m:?}");
    assert!(tool_of("k2").unwrap().contains("interrupted"), "{m:?}");
    let last = m.last().unwrap();
    assert_eq!(last["role"], "user");
    assert!(last["content"].as_str().unwrap().contains("do not redo"));
    let tools = asked[0]["tools"].to_string();
    assert!(
        tools.contains("read_file") && !tools.contains("shell_exec"),
        "{tools}"
    );
}

/// L'historique d'un sous-agent reste après sa fin, pour voir ce qu'il a fait ; seul un échec se reprend.
#[tokio::test]
async fn a_subagent_is_resumed_from_its_history_only_when_it_did_not_complete() {
    let srv = start(vec![
        ("child ok", vec![text("fine")]),
        (
            "child ko",
            vec![tool_call("k1", "list_dir", json!({"path": "."}))],
        ),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child ok"}, {"goal": "child ko"}])),
                text("Dispatched."),
                text("Delivered."),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let ids = tool_result(&frames)["subagent_ids"].clone();
    read_until(&mut c, |f| is_event(f, "message.complete")).await;
    let store = &srv.state.store;
    let (ok, ko) = (ids[0].as_str().unwrap(), ids[1].as_str().unwrap());
    assert!(!store.subagent_history(ok).await.unwrap().is_empty());
    let ok = store.subagent_history_unfinished(ok).await.unwrap();
    assert!(ok.is_empty(), "{ok:?}");
    let ko = store.subagent_history_unfinished(ko).await.unwrap();
    assert!(ko.len() >= 4, "spec, goal, call, result: {ko:?}");
}
