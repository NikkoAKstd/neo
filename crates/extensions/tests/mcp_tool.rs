//! Outils `mcp__…` : résolution par la définition courante, carte d'approbation,
//! rendu, erreurs expurgées.

mod mcp_fake;

use std::sync::Arc;

use mcp_fake::*;
use neo_core::{ApprovalSpec, DynamicTools, Tool, ToolCtx};
use neo_extensions::mcp::{McpDynamicTools, MCP_OUTPUT_MAX_BYTES};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

const SECRET: &str = "ghp_S3cr3tT0k3nValue42";

fn ctx(cancel: CancellationToken) -> ToolCtx {
    let (progress, _rx) = tokio::sync::mpsc::channel(4);
    ToolCtx {
        session_id: "s".into(),
        call_id: "c".into(),
        cancel,
        progress,
        host: None,
    }
}

fn setup() -> (Fixture, McpDynamicTools) {
    let mut gh = http("github");
    gh.secrets = vec![SECRET.to_string()];
    let mut ro = stdio("time");
    ro.require_approval = false;
    let f = fixture(vec![gh, ro]);
    let dynamic = McpDynamicTools::new(f.pool.clone());
    (f, dynamic)
}

fn resolve(d: &McpDynamicTools, key: &str) -> Arc<dyn Tool> {
    d.resolve(key).expect("outil résolu")
}

#[tokio::test(start_paused = true)]
async fn carte_d_approbation_exacte() {
    let (_f, d) = setup();
    let t = resolve(&d, "mcp:github:create-issue");
    assert_eq!(t.name(), "mcp__github__create_issue");
    let args = json!({"title":"Bug","body":"x"});
    assert_eq!(
        t.approval(&args),
        Some(ApprovalSpec {
            command: format!("mcp__github__create_issue {args}"),
            description: "MCP github : create-issue".into(),
            pattern_key: "mcp__github__create_issue".into(),
            allow_session: true,
            allow_permanent: true,
            tainted_by: Vec::new(),
        })
    );
    assert_eq!(t.max_output_bytes(), MCP_OUTPUT_MAX_BYTES);
}

#[tokio::test(start_paused = true)]
async fn carte_coupee_a_4096_octets() {
    let (_f, d) = setup();
    let t = resolve(&d, "mcp:github:echo");
    let card = t.approval(&json!({"text": "é".repeat(5000)})).unwrap();
    assert!(card.command.len() <= 4096, "{}", card.command.len());
    assert!(card.command.starts_with("mcp__github__echo {\"text\":\"é"));
}

#[tokio::test(start_paused = true)]
async fn sans_approbation_aucune_carte() {
    let (_f, d) = setup();
    let t = resolve(&d, "mcp:time:now");
    assert_eq!(t.approval(&json!({})), None);
}

#[tokio::test(start_paused = true)]
async fn the_first_rule_that_applies_decides() {
    use neo_extensions::mcp::ToolGrant::{Allow, Ask, AskEachTime, Off};
    let mut s = http("github");
    let v = |l: &[&str]| l.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>();
    assert_eq!(s.grant("a"), (Ask, "require_approval"));
    s.require_approval = false;
    assert_eq!(s.grant("a"), (Allow, "require_approval"));
    s.ask = v(&["a", "b", "c"]);
    s.allow = v(&["a", "d"]);
    s.include = v(&["a", "b", "d"]);
    s.exclude = v(&["b"]);
    assert_eq!(
        s.grant("a"),
        (AskEachTime, "tools.ask"),
        "ask wins over allow"
    );
    assert_eq!(
        s.grant("b"),
        (Off, "tools.exclude"),
        "exclude wins over all"
    );
    assert_eq!(s.grant("c"), (Off, "tools.include"), "not in the list");
    assert_eq!(s.grant("d"), (Allow, "tools.allow"));
}

#[tokio::test(start_paused = true)]
async fn a_tool_that_asks_each_time_never_offers_to_remember() {
    let (f, d) = setup();
    let mut gh = http("github");
    gh.require_approval = false;
    gh.ask = vec!["echo".into()];
    f.pool.reload(vec![gh]);
    let card = resolve(&d, "mcp:github:echo").approval(&json!({})).unwrap();
    assert!(!card.allow_session && !card.allow_permanent);
    // What was granted for good under the name of the tool does not cover it.
    assert_ne!(card.pattern_key, "mcp__github__echo");
}

#[tokio::test(start_paused = true)]
async fn a_tool_switched_off_is_refused_to_who_already_holds_it() {
    let (f, d) = setup();
    let held = resolve(&d, "mcp:github:echo");
    let mut gh = http("github");
    gh.exclude = vec!["echo".into()];
    f.pool.reload(vec![gh]);
    let out = held
        .call(ctx(CancellationToken::new()), json!({"text": "x"}))
        .await;
    let text = format!("{out:?}");
    assert!(text.contains("switched off by the administrator"), "{text}");
}

#[tokio::test(start_paused = true)]
async fn resolution_par_la_definition_courante() {
    let (f, d) = setup();
    assert!(d.resolve("mcp:nope:x").is_none());
    assert!(d.resolve("bogus").is_none());
    assert!(d.resolve("mcp:github").is_none());
    // Le serveur devient sans carte : la résolution suivante le voit.
    let mut gh = http("github");
    gh.require_approval = false;
    f.pool.reload(vec![gh]);
    assert_eq!(resolve(&d, "mcp:github:echo").approval(&json!({})), None);
    f.pool.reload(vec![]);
    assert!(d.resolve("mcp:github:echo").is_none(), "serveur disparu");
}

#[tokio::test(start_paused = true)]
async fn appel_rend_le_texte() {
    let (f, d) = setup();
    let t = resolve(&d, "mcp:time:echo");
    let out = t
        .call(ctx(CancellationToken::new()), json!({"text":"hello mcp"}))
        .await
        .unwrap();
    assert_eq!(out.content, "hello mcp");
    assert!(!out.truncated);
    assert_eq!(f.world.opens("time"), 1);
}

#[tokio::test(start_paused = true)]
async fn is_error_devient_erreur_d_outil() {
    let (_f, d) = setup();
    let t = resolve(&d, "mcp:time:fail");
    let e = t
        .call(
            ctx(CancellationToken::new()),
            json!({"text":"ECONNREFUSED"}),
        )
        .await
        .unwrap_err();
    assert_eq!(e, "ECONNREFUSED");
}

#[tokio::test(start_paused = true)]
async fn secret_jamais_rendu() {
    let (f, d) = setup();
    // Erreur d'ouverture qui cite le secret.
    f.world
        .fail_open
        .lock()
        .unwrap()
        .insert("github".into(), format!("401 for Bearer {SECRET}"));
    let t = resolve(&d, "mcp:github:echo");
    let e = t
        .call(ctx(CancellationToken::new()), json!({"text":"x"}))
        .await
        .unwrap_err();
    assert!(!e.contains(SECRET), "{e}");
    assert!(e.contains("***"), "{e}");
    f.world.fail_open.lock().unwrap().clear();
    // Résultat, erreur d'outil et erreur distante qui le citent.
    let out = t
        .call(
            ctx(CancellationToken::new()),
            json!({"text": format!("token={SECRET}")}),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "token=***");
    let t = resolve(&d, "mcp:github:fail");
    let e = t
        .call(ctx(CancellationToken::new()), json!({"text": SECRET}))
        .await
        .unwrap_err();
    assert!(!e.contains(SECRET), "{e}");
    let t = resolve(&d, "mcp:github:remote");
    let e = t
        .call(ctx(CancellationToken::new()), json!({"text": SECRET}))
        .await
        .unwrap_err();
    assert!(!e.contains(SECRET), "{e}");
    // Une sortie coupée ne laisse pas de fragment du secret.
    let t = resolve(&d, "mcp:github:echo");
    let long = format!("{}{SECRET}{}", "a".repeat(25_580), "b".repeat(35_000));
    let out = t
        .call(ctx(CancellationToken::new()), json!({"text": long}))
        .await
        .unwrap();
    assert!(out.truncated);
    assert!(!out.content.contains(&SECRET[..5]), "fragment");
}

#[tokio::test(start_paused = true)]
async fn serveur_desactive_et_annulation() {
    let (f, d) = setup();
    f.enabled.disable("time");
    let t = resolve(&d, "mcp:time:echo");
    let e = t
        .call(ctx(CancellationToken::new()), json!({}))
        .await
        .unwrap_err();
    assert_eq!(e, "MCP server 'time' is disabled");

    let t = resolve(&d, "mcp:github:sleep");
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    let h = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        c2.cancel();
    });
    let e = t.call(ctx(cancel), json!({"secs": 100})).await.unwrap_err();
    assert_eq!(e, "MCP call interrupted");
    h.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn schema_minimal_du_nom() {
    let (_f, d) = setup();
    let s: Value = resolve(&d, "mcp:time:now").schema();
    assert_eq!(s["name"], "mcp__time__now");
    assert_eq!(s["parameters"]["type"], "object");
}

/// I3 : un secret dans `mimeType`, à cheval sur la coupe de 64 octets de l'étiquette.
#[tokio::test(start_paused = true)]
async fn secret_dans_une_etiquette_coupee() {
    let (_f, d) = setup();
    let t = resolve(&d, "mcp:github:raw");
    let mime = format!("x/{}{SECRET}", "A".repeat(50));
    let out = t
        .call(
            ctx(CancellationToken::new()),
            json!({"result":{"content":[{"type":"image","mimeType":mime,"data":"AAAA"}]}}),
        )
        .await
        .unwrap();
    assert!(!out.content.contains(&SECRET[..5]), "{}", out.content);
}
