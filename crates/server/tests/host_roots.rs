//! Dossiers de l'hôte côté serveur : `/api/fs/*` avec `@nom` et `/host/nom`, `cwd` de
//! session désignant une racine, phrase du prompt, désaccord serveur/démon, cartes d'approbation.
//! Le démon est factice (il répond selon un script) ; son confinement est testé dans
//! `crates/tools/tests/host_roots.rs`.
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_core::roots::{RootMode, RootSpec};
use neo_server::router;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

fn spec(name: &str, path: &str, mode: RootMode) -> RootSpec {
    RootSpec {
        name: name.into(),
        path: path.into(),
        mode,
    }
}

fn declared() -> Vec<RootSpec> {
    vec![
        spec("projects", "/srv/projects", RootMode::Rw),
        spec("docs", "/srv/docs", RootMode::Ro),
    ]
}

/// What the daemon says it serves.
fn daemon_says(srv: &Srv, roots: &[(&str, &str, bool)]) {
    let list: Vec<Value> = roots
        .iter()
        .map(|(n, m, ro)| json!({"name": n, "mode": m, "os_readonly": ro}))
        .collect();
    srv.daemon.runner.scripted.lock().unwrap().insert(
        "roots_info".into(),
        (true, json!({ "roots": list }).to_string()),
    );
}

fn read_then_done() -> Vec<neo_testkit::Scripted> {
    vec![
        tool_call("t1", "read_file", json!({"path": "notes.txt"})),
        text("done"),
    ]
}

async fn start_roots(roots: Vec<RootSpec>, served: &[(&str, &str, bool)]) -> Srv {
    // The scripted answer is in place before the first call: `start_with` does not call the daemon.
    let srv = start_with(
        vec![
            (
                "work",
                vec![
                    tool_call("t1", "read_file", json!({"path": "notes.txt"})),
                    text("done"),
                ],
            ),
            ("w0", read_then_done()),
            ("w1", read_then_done()),
            ("w2", read_then_done()),
            ("w3", read_then_done()),
            ("w4", read_then_done()),
            ("w5", read_then_done()),
            (
                "mv",
                [read_then_done(), read_then_done(), read_then_done()].concat(),
            ),
            (
                "edit",
                vec![
                    tool_call(
                        "t1",
                        "write_file",
                        json!({"path": "out.txt", "content": "x"}),
                    ),
                    text("done"),
                ],
            ),
            (
                "run",
                vec![
                    tool_call("t1", "shell_exec", json!({"command": "ls"})),
                    text("done"),
                ],
            ),
            (
                "code",
                vec![
                    tool_call("t1", "execute_code", json!({"code": "[]"})),
                    text("done"),
                ],
            ),
            ("plain", vec![text("done")]),
            (
                "ssh",
                vec![
                    tool_call(
                        "t1",
                        "write_file",
                        json!({"path": "@projects/.ssh/authorized_keys", "content": "x"}),
                    ),
                    text("done"),
                ],
            ),
            (
                "sys",
                vec![
                    tool_call(
                        "t1",
                        "write_file",
                        json!({"path": "/etc/hosts", "content": "x"}),
                    ),
                    text("done"),
                ],
            ),
        ],
        |c| c.tools.roots = roots,
    )
    .await;
    daemon_says(&srv, served);
    srv
}

async fn http(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let body = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = router(srv.state.clone())
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn script(srv: &Srv, tool: &str, ok: bool, content: &str) {
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert(tool.into(), (ok, content.into()));
}

fn execs_of(srv: &Srv, tool: &str) -> Vec<(String, Value)> {
    srv.daemon
        .execs()
        .into_iter()
        .filter(|(_, t, _)| t == tool)
        .map(|(s, _, a)| (s, a))
        .collect()
}

const BOTH: &[(&str, &str, bool)] = &[("projects", "rw", false), ("docs", "ro", true)];

// ------------------------------------------------------------ liste vide

#[tokio::test]
async fn r_with_no_root_declared_nothing_changes() {
    let srv = start_roots(vec![], BOTH).await;
    let (st, body) = http(&srv, "GET", "/api/fs/roots", None).await;
    assert_eq!((st, body), (StatusCode::OK, json!({"roots": []})));
    // Not offered, whatever the daemon serves: ENOENT like any path outside a workspace.
    let (_, body) = http(&srv, "GET", "/api/fs/list?path=@projects", None).await;
    assert_eq!(body["error"], "ENOENT");
    let (st, _) = http(
        &srv,
        "GET",
        "/api/fs/read-text?path=/host/projects/a.txt",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // The daemon was never asked about roots.
    assert!(execs_of(&srv, "roots_info").is_empty());
    // Nothing in the prompt, no `cwd` in the tool definitions.
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit_text(&mut c, &rt, "plain").await;
    let req = srv.fake.requests_for("plain").pop().unwrap();
    let system = req["messages"][0]["content"].as_str().unwrap();
    assert!(!system.contains("Host folders"), "{system}");
    let shell = req["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "shell_exec")
        .unwrap();
    assert!(shell["function"]["parameters"]["properties"]
        .get("cwd")
        .is_none());
}

async fn submit_text(c: &mut Client, rt: &str, text: &str) -> Vec<Value> {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": text}),
    )
    .await;
    read_until(c, is_idle).await
}

// ------------------------------------------------------------ /api/fs

#[tokio::test]
async fn r_roots_are_listed_with_the_stricter_mode_and_no_real_path() {
    let srv = start_roots(declared(), BOTH).await;
    let (st, body) = http(&srv, "GET", "/api/fs/roots", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        body["roots"],
        json!([
            {"name": "projects", "mode": "rw", "path": "/host/projects", "virtual": "@projects"},
            {"name": "docs", "mode": "ro", "path": "/host/docs", "virtual": "@docs"},
        ])
    );
    assert!(!body.to_string().contains("/srv"), "{body}");
}

#[tokio::test]
async fn r_server_and_daemon_disagreements_offer_only_what_is_coherent() {
    // Declared on both sides with different modes: the stricter. Declared only here, or only in
    // the daemon: not offered. The daemon is authoritative.
    let srv = start_roots(
        vec![
            spec("projects", "/srv/projects", RootMode::Rw),
            spec("docs", "/srv/docs", RootMode::Rw),
            spec("onlyhere", "/srv/x", RootMode::Rw),
        ],
        &[
            ("projects", "ro", true),
            ("docs", "rw", false),
            ("onlydaemon", "rw", false),
        ],
    )
    .await;
    let (_, body) = http(&srv, "GET", "/api/fs/roots", None).await;
    let seen: Vec<(String, String)> = body["roots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["name"].as_str().unwrap().into(),
                r["mode"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("projects".to_string(), "ro".to_string()),
            ("docs".into(), "rw".into())
        ]
    );
    let (_, l) = http(&srv, "GET", "/api/fs/list?path=@onlydaemon", None).await;
    assert_eq!(l["error"], "ENOENT");
    let (_, l) = http(&srv, "GET", "/api/fs/list?path=@onlyhere", None).await;
    assert_eq!(l["error"], "ENOENT");
    assert!(srv.state.sessions.roots.disagreements().len() >= 2);
}

#[tokio::test]
async fn r_a_daemon_that_does_not_know_roots_offers_nothing() {
    let srv = start_with(vec![], |c| c.tools.roots = declared()).await;
    // No scripted `roots_info`: the fake daemon answers `unknown_tool`, like an older daemon.
    let (_, body) = http(&srv, "GET", "/api/fs/roots", None).await;
    assert_eq!(body, json!({"roots": []}));
}

#[tokio::test]
async fn u_list_read_and_write_text_accept_the_root_prefix_in_both_spellings() {
    // upstream : test_fs_list_sorts_and_hides_noise (formes), test_fs_readers_*, write-text.
    let srv = start_roots(declared(), BOTH).await;
    script(
        &srv,
        "list_dir",
        true,
        "@projects/src/docs/\n@projects/src/b.txt (2 bytes)\n@projects/src/a.txt (1 bytes)",
    );
    let (st, body) = http(&srv, "GET", "/api/fs/list?path=@projects/src", None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let names: Vec<_> = body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, ["docs", "a.txt", "b.txt"]);
    assert_eq!(body["entries"][1]["path"], "@projects/src/a.txt");
    let (_, tool, args) = srv
        .daemon
        .execs()
        .into_iter()
        .rfind(|(_, t, _)| t == "list_dir")
        .unwrap();
    assert_eq!(
        (tool.as_str(), args["path"].as_str()),
        ("list_dir", Some("@projects/src"))
    );

    // The absolute alias answers with absolute paths (a project folder must be absolute).
    let (_, body) = http(&srv, "GET", "/api/fs/list?path=/host/projects/src", None).await;
    assert_eq!(body["entries"][1]["path"], "/host/projects/src/a.txt");
    assert_eq!(
        execs_of(&srv, "list_dir").last().unwrap().1["path"],
        "@projects/src"
    );

    script(&srv, "read_file", true, "hello");
    let (st, body) = http(
        &srv,
        "GET",
        "/api/fs/read-text?path=/host/projects/src/a.rs",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["text"], "hello");
    assert_eq!(body["language"], "rust");
    assert_eq!(body["path"], "/host/projects/src/a.rs");

    script(&srv, "write_file", true, "wrote 2 bytes");
    let (st, body) = http(
        &srv,
        "POST",
        "/api/fs/write-text",
        Some(json!({"path": "@projects/src/a.rs", "content": "x\n"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["path"], "@projects/src/a.rs");
    let w = execs_of(&srv, "write_file").pop().unwrap();
    assert_eq!(w.1["path"], "@projects/src/a.rs");
    // A root itself is a directory, not a file.
    let (st, _) = http(
        &srv,
        "POST",
        "/api/fs/write-text",
        Some(json!({"path": "@projects", "content": "x"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn u_escapes_and_unknown_roots_are_refused_by_the_server_too() {
    // upstream : test_fs_read_text_decode_fallback_stays_in_the_named_folder, ..%2f.
    let srv = start_roots(declared(), BOTH).await;
    for p in [
        "@projects/../x",
        "/host/projects/a/../../x",
        "@projects/a/..",
    ] {
        let (st, _) = http(&srv, "GET", &format!("/api/fs/read-text?path={p}"), None).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{p}");
        let (st, _) = http(
            &srv,
            "POST",
            "/api/fs/write-text",
            Some(json!({"path": p, "content": "x"})),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{p}");
    }
    let (st, _) = http(&srv, "GET", "/api/fs/read-text?path=@nope/x", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert!(execs_of(&srv, "read_file").is_empty());
}

#[tokio::test]
async fn u_a_sensitive_or_read_only_refusal_of_the_daemon_is_a_403() {
    // upstream : test_fs_readers_reject_sensitive_paths, test_fs_write_text_refuses_sensitive_files
    // (403), test_fs_list_hides_sensitive_entries.
    let srv = start_roots(declared(), BOTH).await;
    script(
        &srv,
        "read_file",
        false,
        "refused: sensitive path (credentials or private data)",
    );
    let (st, body) = http(&srv, "GET", "/api/fs/read-text?path=@projects/.env", None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert!(!body.to_string().contains("credentials"), "{body}");
    script(&srv, "write_file", false, "this folder is read-only");
    let (st, _) = http(
        &srv,
        "POST",
        "/api/fs/write-text",
        Some(json!({"path": "@docs/a.txt", "content": "x"})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    script(
        &srv,
        "list_dir",
        false,
        "refused: sensitive path (credentials or private data)",
    );
    let (_, body) = http(&srv, "GET", "/api/fs/list?path=@projects/.ssh", None).await;
    assert_eq!(body["error"], "EACCES");
}

// ------------------------------------------------------------ cwd

async fn session_with_cwd(c: &mut Client, cwd: &str) -> (String, String) {
    let r = call(
        c,
        1,
        "session.create",
        json!({"cols": 96, "source": "desktop", "cwd": cwd}),
    )
    .await;
    (
        r["result"]["session_id"].as_str().unwrap().to_owned(),
        r["result"]["stored_session_id"]
            .as_str()
            .unwrap()
            .to_owned(),
    )
}

#[tokio::test]
async fn r_a_cwd_designating_a_root_is_the_base_of_relative_paths() {
    let srv = start_roots(declared(), BOTH).await;
    let mut c = connect(&srv).await;
    for (i, (cwd, expect)) in [
        ("@projects/app", "@projects/app/notes.txt"),
        ("/host/projects/app", "@projects/app/notes.txt"),
        ("/srv/projects/app", "@projects/app/notes.txt"),
        ("/srv/projects", "@projects/notes.txt"),
    ]
    .into_iter()
    .enumerate()
    {
        let (rt, _) = session_with_cwd(&mut c, cwd).await;
        let frames = submit_text(&mut c, &rt, &format!("w{i}")).await;
        assert!(frames.iter().any(|f| is_event(f, "tool.complete")), "{cwd}");
        let got = execs_of(&srv, "read_file").pop().unwrap().1["path"].clone();
        assert_eq!(got, expect, "{cwd}");
    }
}

#[tokio::test]
async fn r_any_other_cwd_stays_a_plain_label() {
    let srv = start_roots(declared(), BOTH).await;
    let mut c = connect(&srv).await;
    for (i, cwd) in [
        "/tmp/work",
        "/srv/projects2/app",
        "@nothere",
        "/host/other",
        "/srv/projects/../etc",
        "@workspace",
    ]
    .into_iter()
    .enumerate()
    {
        let (rt, _) = session_with_cwd(&mut c, cwd).await;
        submit_text(&mut c, &rt, &format!("w{i}")).await;
        let got = execs_of(&srv, "read_file").pop().unwrap().1["path"].clone();
        assert_eq!(got, "notes.txt", "{cwd}");
    }
    // The label is kept as it was.
    let (_, sid) = session_with_cwd(&mut c, "/tmp/work").await;
    let rec = srv
        .state
        .store
        .get_session(&neo_store::SessionId(sid))
        .await
        .unwrap();
    assert_eq!(rec.cwd.as_deref(), Some("/tmp/work"));
}

#[tokio::test]
async fn r_session_workspace_move_into_and_out_of_a_root() {
    let srv = start_roots(declared(), BOTH).await;
    let mut c = connect(&srv).await;
    let (rt, _) = session_with_cwd(&mut c, "/tmp/work").await;
    submit_text(&mut c, &rt, "mv").await;
    assert_eq!(
        execs_of(&srv, "read_file").pop().unwrap().1["path"],
        "notes.txt"
    );
    let r = call(
        &mut c,
        9,
        "session.workspace.move",
        json!({"session_id": rt, "cwd": "/host/projects/app"}),
    )
    .await;
    assert_eq!(r["result"]["cwd"], "/host/projects/app", "{r}");
    send(
        &mut c,
        3,
        "prompt.submit",
        json!({"session_id": rt, "text": "again"}),
    )
    .await;
    read_until(&mut c, is_idle).await;
    assert_eq!(
        execs_of(&srv, "read_file").pop().unwrap().1["path"],
        "@projects/app/notes.txt"
    );
    let r = call(
        &mut c,
        10,
        "session.workspace.move",
        json!({"session_id": rt, "cwd": "/tmp/elsewhere"}),
    )
    .await;
    assert_eq!(r["result"]["cwd"], "/tmp/elsewhere");
    send(
        &mut c,
        4,
        "prompt.submit",
        json!({"session_id": rt, "text": "and again"}),
    )
    .await;
    read_until(&mut c, is_idle).await;
    assert_eq!(
        execs_of(&srv, "read_file").pop().unwrap().1["path"],
        "notes.txt"
    );
}

#[tokio::test]
async fn r_commands_and_scripts_start_in_the_root_folder_and_the_card_says_so() {
    let srv = start_roots(declared(), BOTH).await;
    let mut c = connect(&srv).await;
    let (rt, _) = session_with_cwd(&mut c, "/host/projects/app").await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "run"}),
    )
    .await;
    let cardf = read_until(&mut c, is_card).await.pop().unwrap();
    let text = cardf.to_string();
    assert!(
        text.contains("host folder") && text.contains("@projects/app"),
        "{text}"
    );
    let r = call(
        &mut c,
        3,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": cardf["params"]["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1, "{r}");
    read_until(&mut c, is_idle).await;
    assert_eq!(
        execs_of(&srv, "shell_exec").pop().unwrap().1["cwd"],
        "@projects/app"
    );

    // A write goes under the folder, and the card shows the virtual path (no real path).
    let (rt2, _) = session_with_cwd(&mut c, "@projects/app").await;
    send(
        &mut c,
        5,
        "prompt.submit",
        json!({"session_id": rt2, "text": "edit"}),
    )
    .await;
    let cardf = read_until(&mut c, is_card).await.pop().unwrap();
    let text = cardf.to_string();
    assert!(text.contains("@projects/app/out.txt"), "{text}");
    assert!(!text.contains("/srv"), "{text}");
    call(
        &mut c,
        6,
        "approval.respond",
        json!({"session_id": rt2, "choice": "deny", "request_id": cardf["params"]["request_id"]}),
    )
    .await;
    read_until(&mut c, is_idle).await;
    assert!(execs_of(&srv, "write_file").is_empty());
}

#[tokio::test]
async fn r_the_server_refuses_a_write_to_a_root_that_is_read_only_before_any_card() {
    // Server says rw, daemon says ro -> effective ro: the call is refused without a card.
    let srv = start_roots(
        vec![spec("docs", "/srv/docs", RootMode::Rw)],
        &[("docs", "ro", true)],
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = session_with_cwd(&mut c, "@docs").await;
    let frames = submit_text(&mut c, &rt, "edit").await;
    assert!(!frames.iter().any(is_card), "no card for a refused write");
    assert!(execs_of(&srv, "write_file").is_empty());
    let result = tool_result(&frames).to_string();
    assert!(result.contains("read-only"), "{result}");
}

// ------------------------------------------------------------ prompt

#[tokio::test]
async fn r_the_prompt_names_roots_and_modes_without_a_real_path() {
    let srv = start_roots(declared(), BOTH).await;
    // The sentence is frozen at creation, from the daemon's answer: ask first.
    srv.state
        .sessions
        .roots
        .refresh(srv.state.sessions.tools.as_ref().unwrap())
        .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit_text(&mut c, &rt, "plain").await;
    let req = srv.fake.requests_for("plain").pop().unwrap();
    let system = req["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("`@projects` (read and write)"), "{system}");
    assert!(system.contains("`@docs` (read-only)"), "{system}");
    assert!(!system.contains("/srv"), "{system}");
    let shell = req["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "shell_exec")
        .unwrap();
    assert!(shell["function"]["parameters"]["properties"]
        .get("cwd")
        .is_some());
}

#[tokio::test]
async fn r_the_internal_roots_tool_is_not_a_tool_of_the_model() {
    let srv = start_roots(declared(), BOTH).await;
    srv.state
        .sessions
        .roots
        .refresh(srv.state.sessions.tools.as_ref().unwrap())
        .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit_text(&mut c, &rt, "plain").await;
    let req = srv.fake.requests_for("plain").pop().unwrap();
    assert!(!offered(&req).iter().any(|n| n == "roots_info"));
}

#[tokio::test]
async fn the_floor_still_refuses_system_and_secret_paths_without_a_card() {
    // The floor judges the path the model gave, before any card, root or not.
    let srv = start_roots(declared(), BOTH).await;
    let mut c = connect(&srv).await;
    for (rt_prompt, cwd) in [("ssh", "@projects"), ("sys", "@projects")] {
        let (rt, _) = session_with_cwd(&mut c, cwd).await;
        let frames = submit_text(&mut c, &rt, rt_prompt).await;
        assert!(!frames.iter().any(is_card), "{rt_prompt}: no card");
        assert!(execs_of(&srv, "write_file").is_empty(), "{rt_prompt}");
        assert!(
            frames.iter().any(|f| is_event(f, "tool.complete")),
            "{rt_prompt}"
        );
    }
}
