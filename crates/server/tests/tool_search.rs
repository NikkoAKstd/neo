//! `tool_search` (catalogue des outils) et `tool_call` (pont des outils paresseux).
//! Cas portés d'upstream : `tests/tools/test_tool_search.py`, `test_tool_search_multiquery.py`.
#![cfg(unix)]

mod support;

use neo_server::agent_tools::tool_search::{build_catalog, search, tokenize};
use neo_store::NewSession;
use serde_json::{json, Value};
use support::*;

fn def(name: &str, description: &str, props: &[&str], required: &[&str]) -> Value {
    let properties: serde_json::Map<String, Value> = props
        .iter()
        .map(|p| ((*p).to_owned(), json!({"type": "string"})))
        .collect();
    json!({"type": "function", "function": {
        "name": name, "description": description,
        "parameters": {"type": "object", "properties": properties, "required": required}
    }})
}

/// A catalog in the spirit of upstream's `issue_defs` fixture.
fn issue_defs() -> Vec<Value> {
    vec![
        def(
            "mcp__tracker__create_issue",
            "Create a new issue in a tracker project.",
            &["title", "body"],
            &["title"],
        ),
        def(
            "mcp__tracker__list_issues",
            "List the issues of a project.",
            &["project", "state"],
            &[],
        ),
        def(
            "mcp__tracker__close_issue",
            "Close an issue by its number.",
            &["number"],
            &["number"],
        ),
        def(
            "mcp__mail__send_email",
            "Send an email message to a recipient.",
            &["to", "subject", "body"],
            &["to"],
        ),
        def(
            "mcp__mail__list_emails",
            "List the emails of a mailbox.",
            &["folder"],
            &[],
        ),
        def(
            "web_fetch",
            "Fetch a web page and return its text.",
            &["url"],
            &["url"],
        ),
        def(
            "read_file",
            "Read a text file from the workspace.",
            &["path"],
            &["path"],
        ),
        def(
            "write_file",
            "Write a text file in the workspace.",
            &["path", "content"],
            &["path", "content"],
        ),
        def("tool_search", "bridge", &[], &[]),
        def("tool_call", "bridge", &["name"], &["name"]),
    ]
}

fn names(defs: &[Value], q: &str, limit: usize) -> Vec<String> {
    let cat = build_catalog(defs, &[]);
    search(&cat, q, limit)
        .into_iter()
        .map(|i| cat[i].name.clone())
        .collect()
}

#[test]
fn the_bridge_tools_are_never_in_the_catalog_and_lazy_is_marked() {
    // Upstream `TestClassification::test_bridge_tools_never_defer`.
    let cat = build_catalog(&issue_defs(), &["web_fetch".to_owned()]);
    assert_eq!(cat.len(), 8);
    assert!(cat
        .iter()
        .all(|e| e.name != "tool_search" && e.name != "tool_call"));
    assert!(cat.iter().find(|e| e.name == "web_fetch").unwrap().lazy);
    assert!(!cat.iter().find(|e| e.name == "read_file").unwrap().lazy);
}

#[test]
fn search_finds_the_relevant_tool_and_respects_the_limit() {
    // Upstream `TestRetrieval`.
    assert_eq!(
        names(&issue_defs(), "send an email", 5)[0],
        "mcp__mail__send_email"
    );
    assert_eq!(names(&issue_defs(), "fetch a web page", 5)[0], "web_fetch");
    let many = names(&issue_defs(), "issue", 2);
    assert_eq!(many.len(), 2);
    assert!(many.iter().all(|n| n.contains("issue")));
}

#[test]
fn a_plural_query_finds_the_singular_name() {
    // Upstream `TestStemming::test_plural_query_finds_singular_tool_name`.
    let got = names(&issue_defs(), "issues", 5);
    assert!(
        got.contains(&"mcp__tracker__create_issue".to_owned()),
        "{got:?}"
    );
    assert_eq!(tokenize("Issues"), tokenize("issue"));
    assert_eq!(tokenize("create_issue"), ["create", "issue"]);
    assert_eq!(tokenize("class"), ["class"], "`ss` is not a plural");
}

#[test]
fn the_rarest_query_word_gates_admission() {
    // Upstream `TestStemming::test_rarest_query_token_gates_admission`: "send email" must not return
    // every tool that only shares the common word.
    let got = names(&issue_defs(), "send email", 8);
    assert_eq!(got[0], "mcp__mail__send_email");
    assert!(
        !got.contains(&"mcp__tracker__create_issue".to_owned()),
        "{got:?}"
    );
    // A word no tool carries admits nothing, even next to a common one.
    assert!(names(&issue_defs(), "file zzzquux", 8).is_empty());
    assert!(names(&issue_defs(), "zzzquux", 8).is_empty());
}

#[test]
fn a_long_query_needs_half_of_its_words() {
    // Upstream `TestRelevanceFloor`.
    let defs = issue_defs();
    // Four answerable words: at least two must match, so a lone incidental word is not enough.
    assert!(names(&defs, "create issue tracker project", 8)
        .contains(&"mcp__tracker__create_issue".to_owned()));
    let weak = names(&defs, "list file mailbox project", 8);
    assert!(!weak.contains(&"web_fetch".to_owned()), "{weak:?}");
    // Short queries are untouched: one matching word is enough.
    assert!(names(&defs, "mailbox", 8).contains(&"mcp__mail__list_emails".to_owned()));
}

#[test]
fn an_exact_name_comes_first_and_bypasses_the_floor() {
    // Upstream `TestCatalogRanking`.
    let defs = issue_defs();
    assert_eq!(names(&defs, "read_file", 5)[0], "read_file");
    assert_eq!(names(&defs, "WRITE_FILE", 5)[0], "write_file");
    assert_eq!(
        names(&defs, "mcp__tracker__close_issue", 5)[0],
        "mcp__tracker__close_issue"
    );
    // An exact name wins over longer siblings that contain its words.
    let defs = vec![
        def("search", "Search things.", &["q"], &[]),
        def(
            "search_files",
            "Search files by pattern in the workspace search tree.",
            &["pattern"],
            &[],
        ),
        def("search_code_search", "Search code search.", &["q"], &[]),
    ];
    assert_eq!(names(&defs, "search", 3)[0], "search");
}

#[test]
fn empty_queries_and_empty_catalogs_find_nothing() {
    assert!(names(&issue_defs(), "", 5).is_empty());
    assert!(names(&issue_defs(), "   ", 5).is_empty());
    assert!(names(&issue_defs(), "!!! ???", 5).is_empty());
    assert!(names(&[], "issue", 5).is_empty());
    assert!(names(&issue_defs(), "issue", 0).is_empty());
}

// ------------------------------------------------------------------ de bout en bout

fn new_session(tools: &str, mcp: &str) -> NewSession {
    NewSession {
        model: "m".into(),
        system_prompt: "sys".into(),
        tools_json: tools.into(),
        mcp_tools_json: mcp.into(),
        cwd: None,
    }
}

/// Texte (sortie ou erreur) de chaque `tool.complete`, dans l'ordre.
fn tool_texts(frames: &[Value]) -> Vec<String> {
    frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .map(|f| {
            let r = &f["params"]["payload"]["result"];
            r["output"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or(r["error"].as_str())
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

/// A resumed session of the data dir, frozen with `tools` and the MCP definitions `mcp`; the model runs
/// `calls` then concludes. Returns the server, the texts of the tools, and the model's requests.
async fn run_calls(
    tools: &str,
    mcp: &str,
    calls: Vec<(&str, Value)>,
    tune: impl FnOnce(&mut neo_store::config::Config),
) -> (Srv, Vec<String>, Vec<Value>, Vec<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let store = neo_store::Store::open(&dir.path().join("neo.db")).unwrap();
    let s = store
        .create_session_in_profile(new_session(tools, mcp), "default")
        .await
        .unwrap();
    store
        .append_message(
            &s.id,
            neo_store::NewMessage {
                role: neo_store::Role::User,
                content: "earlier".into(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
    drop(store);
    let mut script: Vec<_> = calls
        .into_iter()
        .enumerate()
        .map(|(i, (n, a))| tool_call(&format!("t{i}"), n, a))
        .collect();
    script.push(text("ok"));
    let srv = start_in(dir, vec![("go", script)], tune).await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        1,
        "session.resume",
        json!({"session_id": s.id.0, "cols": 96, "source": "desktop"}),
    )
    .await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let frames = submit(&mut c, &rt).await;
    let texts = tool_texts(&frames);
    let reqs = srv.fake.requests();
    (srv, texts, reqs, frames)
}

fn mcp_def() -> String {
    serde_json::to_string(&json!([{
        "definition": {"type": "function", "function": {
            "name": "mcp__demo__ping",
            "description": "Ping the demo server and return pong.",
            "parameters": {"type": "object", "properties": {"host": {"type": "string"}}, "required": ["host"]}
        }},
        "provider_key": "demo:ping"
    }]))
    .unwrap()
}

fn parsed(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or_else(|_| panic!("not JSON: {s}"))
}

#[tokio::test]
async fn the_catalog_lists_and_describes_the_tools_of_the_session_mcp_included() {
    let (_srv, texts, _, _) = run_calls(
        "[\"tool_search\",\"read_file\",\"web_fetch\",\"config\"]",
        &mcp_def(),
        vec![
            ("tool_search", json!({})),
            (
                "tool_search",
                json!({"queries": ["fetch a web page", "ping the demo"]}),
            ),
            (
                "tool_search",
                json!({"names": ["mcp__demo__ping", "read_file", "ghost", "read_file"]}),
            ),
        ],
        |_| {},
    )
    .await;
    let list = parsed(&texts[0]);
    let listed: Vec<&str> = list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    // Only what the session was frozen with (+ MCP), never `tool_search` itself, never other tools.
    assert_eq!(
        listed,
        ["read_file", "web_fetch", "config", "mcp__demo__ping"],
        "{list}"
    );
    let found = parsed(&texts[1]);
    assert_eq!(
        found["results"][0]["matches"][0]["name"], "web_fetch",
        "{found}"
    );
    assert_eq!(found["results"][1]["matches"][0]["name"], "mcp__demo__ping");
    assert_eq!(
        found["results"][1]["matches"][0]["required"],
        json!(["host"])
    );
    let d = parsed(&texts[2]);
    assert_eq!(
        d["described"].as_array().unwrap().len(),
        2,
        "duplicates are described once: {d}"
    );
    assert_eq!(
        d["described"][0]["parameters"]["properties"]["host"]["type"],
        "string"
    );
    assert_eq!(d["not_found"], json!(["ghost"]));
    assert!(d["described"][1]["call"]
        .as_str()
        .unwrap()
        .contains("directly"));
}

#[tokio::test]
async fn the_catalog_is_scoped_to_the_session_tools() {
    // Upstream `TestRegression_ToolsetScoping`: a tool the session does not have is not described.
    let (_srv, texts, _, _) = run_calls(
        "[\"tool_search\",\"read_file\"]",
        "[]",
        vec![
            (
                "tool_search",
                json!({"names": ["web_fetch", "shell_exec", "config"]}),
            ),
            ("tool_search", json!({"query": "fetch a web page"})),
        ],
        |_| {},
    )
    .await;
    let d = parsed(&texts[0]);
    assert_eq!(
        d["not_found"],
        json!(["web_fetch", "shell_exec", "config"]),
        "{d}"
    );
    assert_eq!(parsed(&texts[1])["results"][0]["matches"], json!([]));
}

#[tokio::test]
async fn bad_arguments_are_tool_errors() {
    // Upstream `TestBridgeDispatch::test_tool_search_rejects_empty_and_overcap_queries`, `TestBatchedDescribe`.
    let many_q: Vec<String> = (0..8).map(|i| format!("q{i}")).collect();
    let many_n: Vec<String> = (0..11).map(|i| format!("t{i}")).collect();
    for (args, want) in [
        (json!({"queries": [""]}), "a query is empty"),
        (json!({"query": "   "}), "a query is empty"),
        (json!({"queries": many_q}), "too many"),
        (json!({"names": many_n}), "too many names"),
        (json!({"queries": [1]}), "holds strings"),
        (json!({"names": {"a": 1}}), "string or a list"),
        (json!({"query": "q".repeat(300)}), "too long"),
        (json!({"bogus": 1}), "unknown argument"),
    ] {
        let (_srv, texts, _, _) = run_calls(
            "[\"tool_search\"]",
            "[]",
            vec![("tool_search", args.clone())],
            |_| {},
        )
        .await;
        assert!(texts[0].contains(want), "{args}: {texts:?}");
    }
}

#[tokio::test]
async fn a_bare_string_is_coerced_and_a_limit_is_clamped() {
    // Upstream `test_bare_string_query_coerced_to_single_query`, `test_bare_string_name_coerced`.
    let (_srv, texts, _, _) = run_calls(
        "[\"tool_search\",\"read_file\",\"write_file\"]",
        "[]",
        vec![
            ("tool_search", json!({"query": "file", "limit": 1})),
            ("tool_search", json!({"queries": "file", "limit": 9999})),
            ("tool_search", json!({"names": "read_file"})),
        ],
        |_| {},
    )
    .await;
    assert_eq!(
        parsed(&texts[0])["results"][0]["matches"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        parsed(&texts[1])["results"][0]["matches"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(parsed(&texts[2])["described"][0]["name"], "read_file");
}

#[tokio::test]
async fn a_search_with_no_match_says_how_to_go_on() {
    // Upstream `test_partial_miss_adds_fallback_to_empty_group`.
    let (_srv, texts, _, _) = run_calls(
        "[\"tool_search\",\"read_file\"]",
        "[]",
        vec![(
            "tool_search",
            json!({"queries": ["read a file", "zzzquux"]}),
        )],
        |_| {},
    )
    .await;
    let v = parsed(&texts[0]);
    assert_eq!(v["results"][0]["matches"][0]["name"], "read_file");
    assert!(v["results"][1]["hint"]
        .as_str()
        .unwrap()
        .contains("No tool matches"));
}

#[tokio::test]
async fn the_answer_is_bounded() {
    // 10 described tools of 16 KiB each would be 160 KiB: the answer is cut, with the rest named.
    let mut defs = Vec::new();
    for i in 0..10 {
        let props: serde_json::Map<String, Value> = (0..300)
            .map(|k| {
                (
                    format!("parameter_{i}_{k}"),
                    json!({"type": "string", "description": "x".repeat(40)}),
                )
            })
            .collect();
        defs.push(json!({"definition": {"type": "function", "function": {"name": format!("mcp__big__t{i}"), "description": "big", "parameters": {"type": "object", "properties": props, "required": []}}}, "provider_key": format!("big:t{i}")}));
    }
    let names: Vec<String> = (0..10).map(|i| format!("mcp__big__t{i}")).collect();
    let (_srv, texts, _, _) = run_calls(
        "[\"tool_search\"]",
        &serde_json::to_string(&defs).unwrap(),
        vec![("tool_search", json!({"names": names}))],
        |_| {},
    )
    .await;
    let v = parsed(&texts[0]);
    assert!(texts[0].len() < 60_000, "{}", texts[0].len());
    assert!(
        v["omitted"].as_array().is_some_and(|o| !o.is_empty()),
        "{}",
        &texts[0][..200.min(texts[0].len())]
    );
    assert!(!v["described"].as_array().unwrap().is_empty());
}

// ------------------------------------------------------------------ le chargement paresseux

fn all_tools() -> &'static str {
    "[\"clarify\",\"tool_search\",\"tool_call\",\"read_file\",\"web_fetch\",\"shell_exec\",\"execute_code\"]"
}

#[tokio::test]
async fn lazy_tools_leave_the_list_and_run_through_tool_call_with_a_constant_list() {
    let (srv, texts, reqs, _) = run_calls(
        all_tools(),
        "[]",
        vec![
            ("tool_search", json!({"names": ["web_fetch"]})),
            (
                "tool_call",
                json!({"name": "web_fetch", "arguments": {"url": "https://example.com"}}),
            ),
            (
                "tool_call",
                json!({"name": "web_fetch", "arguments": "{\"url\": \"https://example.org\"}"}),
            ),
            ("read_file", json!({"path": "a.txt"})),
        ],
        |c| c.tools.lazy = vec!["web_fetch".into(), "shell_exec".into()],
    )
    .await;
    let first = offered(&reqs[0]);
    assert!(
        !first.contains(&"web_fetch".to_owned()) && !first.contains(&"shell_exec".to_owned()),
        "{first:?}"
    );
    assert!(
        first.contains(&"tool_search".to_owned())
            && first.contains(&"tool_call".to_owned())
            && first.contains(&"read_file".to_owned())
    );
    // The catalog says `web_fetch` is lazy and how to call it.
    let d = parsed(&texts[0]);
    assert_eq!(d["described"][0]["lazy"], true);
    assert!(d["described"][0]["call"]
        .as_str()
        .unwrap()
        .contains("tool_call"));
    // The nested call reached the daemon and came back.
    assert!(texts[1].contains("hello from the web"), "{texts:?}");
    assert!(
        texts[2].contains("hello from the web") && texts[2].contains("example.org"),
        "{texts:?}"
    );
    assert_eq!(texts[3], "content of \"a.txt\"");
    assert!(srv
        .daemon
        .execs()
        .iter()
        .any(|(_, t, a)| t == "web_fetch" && a["url"] == "https://example.com"));
    // Prompt cache: the very same list in every request of the conversation.
    assert_eq!(reqs.len(), 5);
    for r in &reqs {
        assert_eq!(offered(r), first);
    }
}

#[tokio::test]
async fn tool_call_only_reaches_lazy_tools_and_never_itself() {
    // Upstream `test_unwrap_rejects_core_tool_attempt`, `test_resolve_underlying_call_rejects_recursion`.
    let (srv, texts, _, _) = run_calls(
        all_tools(),
        "[]",
        vec![
            (
                "tool_call",
                json!({"name": "read_file", "arguments": {"path": "x"}}),
            ),
            ("tool_call", json!({"name": "tool_call", "arguments": {}})),
            ("tool_call", json!({"name": "tool_search", "arguments": {}})),
            ("tool_call", json!({"name": "ghost"})),
            ("tool_call", json!({"name": ""})),
            ("tool_call", json!({})),
            (
                "tool_call",
                json!({"name": "web_fetch", "arguments": "not json"}),
            ),
            ("tool_call", json!({"name": "web_fetch", "arguments": [1]})),
            ("tool_call", json!({"name": "web_fetch", "arguments": {}})),
            ("tool_call", json!({"name": "web_fetch", "extra": 1})),
        ],
        |c| c.tools.lazy = vec!["web_fetch".into()],
    )
    .await;
    assert!(texts[0].contains("is not a lazy tool"), "{texts:?}");
    assert!(texts[1].contains("bridge tools themselves"), "{texts:?}");
    assert!(texts[2].contains("bridge tools themselves"), "{texts:?}");
    assert!(texts[3].contains("is not a lazy tool"), "{texts:?}");
    assert!(texts[4].contains("`name` is required"), "{texts:?}");
    assert!(
        texts[5].contains("missing required argument `name`"),
        "{texts:?}"
    );
    assert!(texts[6].contains("must be a JSON object"), "{texts:?}");
    assert!(texts[7].contains("must be a JSON object"), "{texts:?}");
    // Upstream `TestDeferredCallSchemaProbe`: the required arguments are checked before the tool runs.
    assert!(
        texts[8].contains("missing required argument `url`"),
        "{texts:?}"
    );
    assert!(texts[9].contains("unknown argument"), "{texts:?}");
    assert!(
        srv.daemon
            .execs()
            .iter()
            .all(|(_, t, _)| t != "web_fetch" && t != "read_file"),
        "nothing reached the daemon"
    );
}

#[tokio::test]
async fn a_lazy_tool_called_through_the_bridge_asks_its_own_card() {
    let dir = tempfile::tempdir().unwrap();
    let store = neo_store::Store::open(&dir.path().join("neo.db")).unwrap();
    let s = store
        .create_session_in_profile(new_session(all_tools(), "[]"), "default")
        .await
        .unwrap();
    store
        .append_message(
            &s.id,
            neo_store::NewMessage {
                role: neo_store::Role::User,
                content: "earlier".into(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
    drop(store);
    let srv = start_in(
        dir,
        vec![(
            "go",
            vec![
                tool_call(
                    "t1",
                    "tool_call",
                    json!({"name": "shell_exec", "arguments": {"command": "touch /tmp/zzz-a2"}}),
                ),
                text("ok"),
            ],
        )],
        |c| c.tools.lazy = vec!["shell_exec".into()],
    )
    .await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        1,
        "session.resume",
        json!({"session_id": s.id.0, "cols": 96, "source": "desktop"}),
    )
    .await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let mut card = None;
    loop {
        let f = next_json(&mut c).await;
        if is_card(&f) {
            card = Some(f.clone());
            let r = call(&mut c, 3, "approval.respond", json!({"session_id": rt, "choice": "deny", "request_id": f["params"]["request_id"]})).await;
            assert_eq!(r["result"]["resolved"], 1);
        }
        if is_idle(&f) {
            break;
        }
    }
    let card = card.expect("shell_exec asked a card");
    assert!(
        !card["params"]["description"]
            .as_str()
            .unwrap()
            .starts_with("via tool_call: "),
        "{card}"
    );
    assert!(card["params"]["command"]
        .as_str()
        .unwrap()
        .contains("touch /tmp/zzz-a2"));
    assert!(srv.daemon.execs().is_empty(), "denied: nothing ran");
}

#[tokio::test]
async fn without_lazy_tools_everything_is_sent_and_tool_call_is_not_registered() {
    let (srv, _, reqs, _) = run_calls(all_tools(), "[]", vec![("tool_search", json!({}))], |c| {
        c.tools.lazy.clear()
    })
    .await;
    assert!(
        !srv.state.sessions.tool_registered("tool_call"),
        "no lazy tool: no bridge"
    );
    assert!(srv.state.sessions.tool_registered("tool_search"));
    let first = offered(&reqs[0]);
    assert!(
        first.contains(&"web_fetch".to_owned()) && first.contains(&"shell_exec".to_owned()),
        "everything is sent: {first:?}"
    );
    let (_, names) = {
        let (s, ..) = run_calls(all_tools(), "[]", vec![], |c| c.tools.lazy.clear()).await;
        s.state
            .sessions
            .frozen_for_new_session(false, "default")
            .await
    };
    assert!(!names.iter().any(|n| n == "tool_call"), "{names:?}");
    let (s2, ..) = run_calls(all_tools(), "[]", vec![], |c| {
        c.tools.lazy = vec!["web_fetch".into()]
    })
    .await;
    assert!(s2.state.sessions.tool_registered("tool_call"));
    let (_, names) = s2
        .state
        .sessions
        .frozen_for_new_session(false, "default")
        .await;
    assert!(
        names.iter().any(|n| n == "tool_call") && names.iter().any(|n| n == "tool_search"),
        "{names:?}"
    );
}

#[tokio::test]
async fn a_lazy_execute_code_runs_as_the_call_of_the_model_it_is() {
    // Refused to scripts (`forbidden_nested`), not to the model: through the bridge it is the same call
    // as by its own name, with the same card.
    let (_srv, texts, _, _) = run_calls(
        all_tools(),
        "[]",
        vec![(
            "tool_call",
            json!({"name": "execute_code", "arguments": {"code": "[]"}}),
        )],
        |c| {
            c.tools.lazy = vec!["execute_code".into()];
            c.approvals.mode = neo_core::ApprovalMode::Off;
        },
    )
    .await;
    assert!(
        !texts[0].contains("cannot be called from a tool"),
        "{texts:?}"
    );
}
