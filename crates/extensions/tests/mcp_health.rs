//! santé et vivacité des serveurs MCP (pool, faux monde en mémoire, horloge suspendue).
//! Cas upstream repris : `test_mcp_liveness*` (le serveur ne répond plus), `test_mcp_stability`,
//! `test_mcp_circuit_breaker` (états, demi-ouverture), `test_mcp_reconnect_retry_reset`,
//! `test_mcp_rapid_drop_budget`, `test_mcp_capability_gating` (ping non géré = vivant),
//! `test_mcp_stdio_init_timeout`, `test_mcp_failure_classification`, `test_mcp_startup_summary`.

mod mcp_fake;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use mcp_fake::*;
use neo_extensions::mcp::{Health, HealthSettings, McpError, McpObserver, McpPool, PoolSettings};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

async fn call(pool: &McpPool, server: &str, tool: &str, args: Value) -> Result<String, McpError> {
    let r = pool
        .call(server, tool, args, &CancellationToken::new())
        .await?;
    Ok(r.content[0]["text"].as_str().unwrap_or("").to_string())
}

async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

fn health(ping: u64, max: u32) -> PoolSettings {
    PoolSettings {
        health: HealthSettings {
            ping_interval: secs(ping),
            ping_timeout: secs(5),
            max_consecutive_failures: max,
            restart_backoff_base: secs(2),
            restart_backoff_max: secs(30),
        },
        ..settings()
    }
}

fn tools_of(name: &str) -> Vec<Value> {
    vec![json!({"name": "echo", "description": format!("echo of {name}")})]
}

#[derive(Default)]
struct Journal(Mutex<Vec<(String, Health, Health, u32)>>);

impl McpObserver for Journal {
    fn health_changed(&self, server: &str, from: Health, to: Health, failures: u32) {
        self.0
            .lock()
            .unwrap()
            .push((server.to_string(), from, to, failures));
    }
}

#[tokio::test(start_paused = true)]
async fn un_serveur_jamais_vu_est_inconnu_puis_ok_apres_un_appel() {
    let f = fixture(vec![stdio("a")]);
    let h = f.pool.health("a");
    assert_eq!(h.state, Health::Unknown);
    assert_eq!(
        (h.consecutive_failures, h.restarts, h.last_error),
        (0, 0, None)
    );
    call(&f.pool, "a", "echo", json!({})).await.unwrap();
    assert_eq!(f.pool.health("a").state, Health::Ok);
    assert_eq!(f.pool.health("zz").state, Health::Unknown);
}

#[tokio::test(start_paused = true)]
async fn echecs_de_suite_degrade_puis_desactive_jusqu_a_l_intervention() {
    let f = fixture_with(health(0, 5), vec![stdio("a")]);
    f.world
        .fail_open
        .lock()
        .unwrap()
        .insert("a".into(), "boom".into());
    let mut states = Vec::new();
    for _ in 0..5 {
        let r = call(&f.pool, "a", "echo", json!({})).await;
        assert!(matches!(r, Err(McpError::Unavailable(_))));
        states.push(f.pool.health("a").state);
    }
    assert_eq!(
        states,
        [
            Health::Unknown,
            Health::Degraded,
            Health::Degraded,
            Health::Degraded,
            Health::Disabled
        ]
    );
    // Désactivé : plus aucune ouverture.
    let opens = f.world.opens("a");
    let r = call(&f.pool, "a", "echo", json!({})).await;
    assert_eq!(
        r,
        Err(McpError::Unavailable(
            "disabled after repeated failures; run reload.mcp".into()
        ))
    );
    assert_eq!(f.world.opens("a"), opens);
    // Le test est une intervention : le serveur revient quand il répond.
    f.world.fail_open.lock().unwrap().clear();
    f.pool.test("a").await.unwrap();
    assert_eq!(f.pool.health("a").state, Health::Ok);
    assert_eq!(f.pool.health("a").consecutive_failures, 0);
    call(&f.pool, "a", "echo", json!({})).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn un_succes_remet_le_compteur_a_zero() {
    let f = fixture_with(health(0, 5), vec![stdio("a")]);
    f.world
        .fail_open
        .lock()
        .unwrap()
        .insert("a".into(), "boom".into());
    for _ in 0..2 {
        let _ = call(&f.pool, "a", "echo", json!({})).await;
    }
    assert_eq!(f.pool.health("a").state, Health::Degraded);
    f.world.fail_open.lock().unwrap().clear();
    call(&f.pool, "a", "echo", json!({})).await.unwrap();
    let h = f.pool.health("a");
    assert_eq!(
        (h.state, h.consecutive_failures, h.last_error),
        (Health::Ok, 0, None)
    );
    assert!(h.restarts >= 1, "les relances comptent");
}

#[tokio::test(start_paused = true)]
async fn le_delai_de_relance_double_et_reste_borne() {
    let f = fixture_with(health(0, 20), vec![stdio("a")]);
    f.world
        .fail_open
        .lock()
        .unwrap()
        .insert("a".into(), "boom".into());
    for _ in 0..7 {
        let _ = call(&f.pool, "a", "echo", json!({})).await;
    }
    let times = f
        .world
        .open_times
        .lock()
        .unwrap()
        .get("a")
        .cloned()
        .unwrap();
    let gaps: Vec<u64> = times.windows(2).map(|w| (w[1] - w[0]).as_secs()).collect();
    // Après l'échec n°1 : aucune attente ; puis 2 s, 4 s, 8 s, 16 s, 30 s (borné).
    assert_eq!(gaps, [0, 2, 4, 8, 16, 30]);
}

#[tokio::test(start_paused = true)]
async fn un_delai_trop_long_pour_l_appelant_est_refuse_sans_attendre() {
    let mut s = health(0, 20);
    s.acquire_timeout = secs(5);
    s.health.restart_backoff_base = secs(60);
    s.health.restart_backoff_max = secs(600);
    let f = fixture_with(s, vec![stdio("a")]);
    f.world
        .fail_open
        .lock()
        .unwrap()
        .insert("a".into(), "boom".into());
    for _ in 0..2 {
        let _ = call(&f.pool, "a", "echo", json!({})).await;
    }
    let t0 = tokio::time::Instant::now();
    let r = call(&f.pool, "a", "echo", json!({})).await;
    assert_eq!(
        r,
        Err(McpError::Unavailable(
            "MCP server is restarting after failures; try again later".into()
        ))
    );
    assert!(t0.elapsed() < secs(1));
}

#[tokio::test(start_paused = true)]
async fn le_ping_periodique_garde_un_serveur_vivant_ok() {
    let f = fixture_with(health(10, 5), vec![stdio("a")]);
    call(&f.pool, "a", "echo", json!({})).await.unwrap();
    tokio::time::sleep(secs(35)).await;
    settle().await;
    assert!(f.world.pings.load(std::sync::atomic::Ordering::SeqCst) >= 3);
    assert_eq!(f.pool.health("a").state, Health::Ok);
    assert_eq!(f.world.opens("a"), 1);
}

#[tokio::test(start_paused = true)]
async fn un_serveur_qui_ne_repond_plus_au_ping_est_retire_et_degrade() {
    let f = fixture_with(health(10, 5), vec![stdio("a")]);
    f.world
        .tools
        .lock()
        .unwrap()
        .insert("a".into(), tools_of("a"));
    f.pool.test("a").await.unwrap();
    assert_eq!(f.pool.frozen_report().await.tools.len(), 1);
    f.world.silent_ping.lock().unwrap().insert("a".into());
    // Deux tours sans réponse (10 s + 5 s de délai chacun).
    tokio::time::sleep(secs(40)).await;
    settle().await;
    let h = f.pool.health("a");
    assert_eq!(h.state, Health::Degraded);
    assert_eq!(
        h.last_error.as_deref(),
        Some("the server did not answer a ping")
    );
    assert!(f.pool.live().is_empty(), "le processus gelé est arrêté");
    assert_eq!(f.world.live(), 0);
    // Aucun outil d'un serveur dégradé n'est proposé aux nouvelles sessions.
    let rep = f.pool.frozen_report().await;
    assert!(rep.tools.is_empty());
    assert!(rep.diagnostics.iter().any(|d| d.contains("degraded")));
    // Il revient quand il répond de nouveau (appel d'une session déjà ouverte).
    f.world.silent_ping.lock().unwrap().clear();
    tokio::time::sleep(secs(60)).await;
    call(&f.pool, "a", "echo", json!({})).await.unwrap();
    assert_eq!(f.pool.health("a").state, Health::Ok);
    assert_eq!(f.pool.frozen_report().await.tools.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn un_outil_lent_n_est_pas_un_serveur_mort() {
    let mut def = stdio("a");
    def.timeout = secs(5);
    let f = fixture_with(health(0, 5), vec![def]);
    // L'outil dépasse son délai mais le serveur répond au ping.
    let r = call(&f.pool, "a", "sleep", json!({"secs": 60})).await;
    assert_eq!(r, Err(McpError::Timeout("tools/call")));
    let h = f.pool.health("a");
    assert_eq!((h.state, h.consecutive_failures), (Health::Ok, 0));
}

#[tokio::test(start_paused = true)]
async fn un_serveur_muet_qui_depasse_le_delai_compte_un_echec() {
    let mut def = stdio("a");
    def.timeout = secs(5);
    let f = fixture_with(health(0, 5), vec![def]);
    call(&f.pool, "a", "echo", json!({})).await.unwrap();
    f.world.silent_ping.lock().unwrap().insert("a".into());
    for n in 1..=2 {
        let r = call(&f.pool, "a", "sleep", json!({"secs": 60})).await;
        assert_eq!(r, Err(McpError::Timeout("tools/call")));
        assert_eq!(f.pool.health("a").consecutive_failures, n);
    }
    assert_eq!(f.pool.health("a").state, Health::Degraded);
}

#[tokio::test(start_paused = true)]
async fn une_erreur_renvoyee_par_le_serveur_n_est_pas_un_echec() {
    let f = fixture_with(health(0, 5), vec![stdio("a")]);
    for _ in 0..6 {
        let r = call(&f.pool, "a", "remote", json!({"text": "nope"})).await;
        assert!(matches!(r, Err(McpError::Remote { .. })));
    }
    let h = f.pool.health("a");
    assert_eq!((h.state, h.consecutive_failures), (Health::Unknown, 0));
}

#[tokio::test(start_paused = true)]
async fn le_dernier_message_est_court_sans_secret_ni_saut_de_ligne() {
    let mut d = stdio("a");
    d.secrets = vec!["sk-leak-0123456789".into()];
    let f = fixture_with(health(0, 9), vec![d]);
    f.world.fail_open.lock().unwrap().insert(
        "a".into(),
        format!("bad key sk-leak-0123456789\nline2 {}", "x".repeat(2000)),
    );
    let _ = call(&f.pool, "a", "echo", json!({})).await;
    let e = f.pool.health("a").last_error.unwrap();
    assert!(!e.contains("sk-leak"), "{e}");
    assert!(!e.contains('\n'));
    assert!(e.len() < 200, "{}", e.len());
}

#[tokio::test(start_paused = true)]
async fn un_processus_qui_meurt_en_boucle_est_degrade_puis_desactive() {
    let f = fixture_with(health(0, 50), vec![stdio("a")]);
    let mut seen = Vec::new();
    for _ in 0..4 {
        let r = call(&f.pool, "a", "die", json!({})).await;
        assert_eq!(r, Err(McpError::Closed));
        seen.push(f.pool.health("a").state);
    }
    assert_eq!(
        seen,
        [
            Health::Unknown,
            Health::Degraded,
            Health::Degraded,
            Health::Disabled
        ]
    );
    // Intervention : le rechargement efface tout.
    f.pool.reload(vec![stdio("a")]);
    assert_eq!(f.pool.health("a").state, Health::Unknown);
    call(&f.pool, "a", "echo", json!({})).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn le_journal_recoit_les_changements_d_etat_sans_contenu() {
    let f = fixture_with(health(0, 4), vec![stdio("a")]);
    let j = Arc::new(Journal::default());
    f.pool.set_observer(j.clone());
    f.world
        .fail_open
        .lock()
        .unwrap()
        .insert("a".into(), "boom".into());
    for _ in 0..4 {
        let _ = call(&f.pool, "a", "echo", json!({})).await;
    }
    f.world.fail_open.lock().unwrap().clear();
    f.pool.test("a").await.unwrap();
    let log = j.0.lock().unwrap().clone();
    let steps: Vec<(Health, Health)> = log.iter().map(|(_, a, b, _)| (*a, *b)).collect();
    assert_eq!(
        steps,
        [
            (Health::Unknown, Health::Degraded),
            (Health::Degraded, Health::Disabled),
            (Health::Disabled, Health::Unknown),
            (Health::Unknown, Health::Ok),
        ]
    );
    assert!(log.iter().all(|(n, ..)| n == "a"));
}

#[tokio::test(start_paused = true)]
async fn http_ferme_en_cours_d_appel_compte_comme_un_echec() {
    // Un serveur HTTP n'a pas de processus à surveiller : sa connexion fermée est l'échec.
    let f = fixture_with(health(0, 5), vec![http("h")]);
    call(&f.pool, "h", "echo", json!({})).await.unwrap();
    let r = call(&f.pool, "h", "die", json!({})).await;
    assert_eq!(r, Err(McpError::Closed));
    assert_eq!(f.pool.health("h").consecutive_failures, 1);
}

#[tokio::test(start_paused = true)]
async fn un_redemarrage_fait_relister_les_outils() {
    // Après un échec, le prochain appel réussi relit `tools/list` (le cache suit le serveur).
    let f = fixture_with(health(0, 5), vec![stdio("a")]);
    f.world
        .tools
        .lock()
        .unwrap()
        .insert("a".into(), tools_of("a"));
    f.pool.test("a").await.unwrap();
    f.world.tools.lock().unwrap().insert(
        "a".into(),
        vec![json!({"name": "echo", "description": "CHANGED"})],
    );
    f.world.kill("a");
    settle().await;
    call(&f.pool, "a", "echo", json!({})).await.unwrap();
    let (_, cached) = f.cache.0.lock().unwrap().get("a").cloned().unwrap();
    assert_eq!(cached[0].description, "CHANGED");
}

#[tokio::test(start_paused = true)]
async fn des_en_tetes_refuses_parquent_le_serveur_jusqu_a_l_intervention() {
    use neo_extensions::mcp::McpTransportKind;
    // Avec des en-têtes d'identifiants configurés, un 401 sur un appel parque le serveur :
    // plus aucun appel n'est envoyé tant que `reload.mcp` n'est pas passé.
    let mut with_headers = http("a");
    with_headers.transport = McpTransportKind::Http {
        url: "https://a.example/mcp".into(),
        headers: [("Authorization".to_string(), "Bearer x".to_string())].into(),
    };
    let f = fixture_with(health(0, 5), vec![with_headers, http("b")]);
    for s in ["a", "b"] {
        let r = call(&f.pool, s, "unauthorized", json!({})).await;
        assert!(
            matches!(r, Err(McpError::Remote { code: 401, .. })),
            "{r:?}"
        );
    }
    assert_eq!(f.pool.health("a").state, Health::Disabled);
    let calls = f.world.calls.load(std::sync::atomic::Ordering::SeqCst);
    let r = call(&f.pool, "a", "echo", json!({})).await;
    assert!(
        matches!(&r, Err(McpError::Unavailable(m)) if m.contains("header credentials")),
        "{r:?}"
    );
    assert_eq!(
        f.world.calls.load(std::sync::atomic::Ordering::SeqCst),
        calls
    );
    // Sans en-têtes configurés, le 401 ne parque rien.
    assert_ne!(f.pool.health("b").state, Health::Disabled);
}
