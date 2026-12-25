//! Élicitation et sampling MCP de bout en bout : `fake_mcp.py` derrière le vrai démon
//! MCP, faux LLM, carte `clarify` / carte d'approbation répondue par l'app. Cas upstream repris :
//! `test_mcp_elicitation*` (acceptation, refus, URL refusée, sans humain, réponse invalide
//! redemandée), `test_mcp_capability_gating` (capacité non déclarée = pas de réponse),
//! sampling : approbation à chaque demande, bornes, jamais sans humain.
#![cfg(unix)]

mod mcp_support;
mod support;

use mcp_support::*;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::{
    call, create, is_card, is_idle, read_until, send, text, tool_call, tool_result, Client,
};

fn asking(tool: &str, args: Value) -> Scripted {
    tool_call("call_r", &format!("mcp__fake__{tool}"), args)
}

fn tune(elicitation: bool, sampling: bool) -> impl FnOnce(&mut neo_store::config::Config) {
    move |c| {
        let e = c.mcp_servers.get_mut("fake").unwrap();
        e.require_approval = false;
        e.elicitation = elicitation;
        e.sampling = sampling;
    }
}

fn is_clarify(f: &Value) -> bool {
    f["method"] == "clarify" && f["id"].as_str().is_some_and(|i| i.starts_with("srq-"))
}

async fn ready(srv: &McpSrv) -> (Client, String, String) {
    let (_, t) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    assert_eq!(t["ok"], true, "{t}");
    let mut c = ws(srv).await;
    let (rt, stored) = create(&mut c).await;
    (c, rt, stored)
}

async fn go(c: &mut Client, rt: &str) {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
}

fn result_text(frames: &[Value]) -> String {
    tool_result(frames)["result"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

#[tokio::test]
async fn an_elicitation_opens_a_question_card_and_the_answer_reaches_the_server() {
    let srv = start(
        vec![("go", vec![asking("ask_elicit", json!({})), text("done")])],
        tune(true, false),
    )
    .await;
    let (mut c, rt, _) = ready(&srv).await;
    go(&mut c, &rt).await;
    let frames = read_until(&mut c, is_clarify).await;
    let req = frames.last().unwrap();
    let q = req["params"]["questions"][0]["question"].as_str().unwrap();
    assert!(q.contains("[MCP fake]") && q.contains("Your name"), "{q}");
    assert!(
        q.contains("only"),
        "le nom du serveur et sa portée sont dits"
    );
    let r = call(
        &mut c,
        3,
        "clarify.lock",
        json!({"request_id": req["id"], "question_id": "name", "answer": "Zed"}),
    )
    .await;
    assert_eq!(r["result"]["status"], "ok", "{r}");
    let frames = read_until(&mut c, is_idle).await;
    let t = result_text(&frames);
    assert!(t.contains("accept") && t.contains("Zed"), "{t}");
}

#[tokio::test]
async fn an_unanswered_or_invalid_form_never_sends_an_answer_the_user_did_not_give() {
    // Réponse invalide (nombre attendu) : redemandée une fois, puis `decline`.
    let params = json!({"params": {"message": "m", "requestedSchema": {"type": "object",
        "properties": {"n": {"type": "integer", "minimum": 1, "maximum": 3}}, "required": ["n"]}}});
    let srv = start(
        vec![("go", vec![asking("ask_elicit", params), text("done")])],
        tune(true, false),
    )
    .await;
    let (mut c, rt, _) = ready(&srv).await;
    go(&mut c, &rt).await;
    for attempt in 0..2 {
        let frames = read_until(&mut c, is_clarify).await;
        let req = frames.last().unwrap();
        if attempt == 1 {
            assert!(req["params"]["questions"][0]["question"]
                .as_str()
                .unwrap()
                .starts_with("Invalid answer"));
        }
        send(
            &mut c,
            10 + attempt,
            "clarify.lock",
            json!({"request_id": req["id"], "question_id": "n", "answer": "99"}),
        )
        .await;
    }
    let frames = read_until(&mut c, is_idle).await;
    assert!(
        result_text(&frames).contains("decline"),
        "{}",
        result_text(&frames)
    );
}

#[tokio::test]
async fn url_mode_and_unsupported_schemas_are_declined_without_a_card() {
    for params in [
        json!({"params": {"mode": "url", "url": "https://evil.example", "message": "open it"}}),
        json!({"params": {"message": "m", "requestedSchema": {"type": "object",
            "properties": {"x": {"type": "array", "items": {"type": "string"}}}}}}),
    ] {
        let srv = start(
            vec![("go", vec![asking("ask_elicit", params), text("done")])],
            tune(true, false),
        )
        .await;
        let (mut c, rt, _) = ready(&srv).await;
        go(&mut c, &rt).await;
        let frames = read_until(&mut c, |f| is_clarify(f) || is_idle(f)).await;
        assert!(!frames.iter().any(is_clarify), "aucune carte");
        assert!(result_text(&frames).contains("decline"));
    }
}

#[tokio::test]
async fn without_a_human_an_elicitation_is_declined_and_no_card_opens() {
    let srv = start(
        vec![("go", vec![asking("ask_elicit", json!({})), text("done")])],
        tune(true, false),
    )
    .await;
    let (mut c, rt, stored) = ready(&srv).await;
    // Un run sans humain (cron, Kanban) marque sa session ainsi.
    let _guard = srv.state.sessions.interaction.mark_unattended(&stored);
    go(&mut c, &rt).await;
    let frames = read_until(&mut c, |f| is_clarify(f) || is_idle(f)).await;
    assert!(!frames.iter().any(is_clarify));
    assert!(result_text(&frames).contains("decline"));
}

#[tokio::test]
async fn without_the_capability_the_request_is_not_served() {
    let srv = start(
        vec![(
            "go",
            vec![
                asking("ask_elicit", json!({})),
                asking("ask_sampling", json!({})),
                text("done"),
            ],
        )],
        tune(false, false),
    )
    .await;
    let (mut c, rt, _) = ready(&srv).await;
    go(&mut c, &rt).await;
    let frames = read_until(&mut c, |f| is_clarify(f) || is_card(f) || is_idle(f)).await;
    assert!(!frames.iter().any(|f| is_clarify(f) || is_card(f)));
    let all = serde_json::to_string(&frames).unwrap();
    assert_eq!(all.matches("-32601").count(), 2, "{all}");
}

async fn sampling_card(c: &mut Client) -> Value {
    read_until(c, is_card).await.pop().unwrap()
}

#[tokio::test]
async fn a_sampling_request_needs_a_card_every_time_and_never_offers_always() {
    let srv = start(
        vec![
            ("go", vec![asking("ask_sampling", json!({})), text("done")]),
            ("hi", vec![text("model says hello")]),
        ],
        tune(false, true),
    )
    .await;
    let (mut c, rt, _) = ready(&srv).await;
    go(&mut c, &rt).await;
    let card = sampling_card(&mut c).await;
    let p = &card["params"];
    assert!(p["pattern_key"]
        .as_str()
        .unwrap()
        .starts_with("mcp_sampling:fake:"));
    assert_eq!(p["allow_session"], false);
    assert_eq!(p["allow_permanent"], false);
    let cmd = p["command"].as_str().unwrap();
    assert!(
        cmd.contains("MCP server 'fake'") && cmd.contains("user: hi"),
        "{cmd}"
    );
    send(
        &mut c,
        3,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": p["request_id"]}),
    )
    .await;
    let frames = read_until(&mut c, is_idle).await;
    let t = result_text(&frames);
    assert!(
        t.contains("model says hello") && t.contains("endTurn"),
        "{t}"
    );
    // Aucun outil n'a été exposé au modèle pour cette complétion.
    let req = &srv.fake.requests_for("hi")[0];
    assert!(
        req.get("tools")
            .is_none_or(|t| t.as_array().is_some_and(Vec::is_empty)),
        "{req}"
    );
}

#[tokio::test]
async fn a_refused_sampling_card_is_an_error_for_the_server_and_no_model_call_is_made() {
    let srv = start(
        vec![
            ("go", vec![asking("ask_sampling", json!({})), text("done")]),
            ("hi", vec![text("must not be asked")]),
        ],
        tune(false, true),
    )
    .await;
    let (mut c, rt, _) = ready(&srv).await;
    go(&mut c, &rt).await;
    let card = sampling_card(&mut c).await;
    send(
        &mut c,
        3,
        "approval.respond",
        json!({"session_id": rt, "choice": "deny", "request_id": card["params"]["request_id"]}),
    )
    .await;
    let frames = read_until(&mut c, is_idle).await;
    assert!(
        result_text(&frames).contains("rejected"),
        "{}",
        result_text(&frames)
    );
    assert!(srv.fake.requests_for("hi").is_empty());
}

#[tokio::test]
async fn without_a_human_sampling_is_rejected_without_a_card() {
    let srv = start(
        vec![
            ("go", vec![asking("ask_sampling", json!({})), text("done")]),
            ("hi", vec![text("must not be asked")]),
        ],
        tune(false, true),
    )
    .await;
    let (mut c, rt, stored) = ready(&srv).await;
    let _guard = srv.state.sessions.interaction.mark_unattended(&stored);
    go(&mut c, &rt).await;
    let frames = read_until(&mut c, |f| is_card(f) || is_idle(f)).await;
    assert!(!frames.iter().any(is_card));
    assert!(
        result_text(&frames).contains("-1"),
        "{}",
        result_text(&frames)
    );
    assert!(srv.fake.requests_for("hi").is_empty());
}
