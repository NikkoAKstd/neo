//! Acceptation des skills, de MCP et de la mémoire, de bout en bout, WebSocket et REST réels : agent réel, faux LLM scripté, vrai
//! démon MCP (`serve_mcp`, sans cgroup : l'isolation relève de `verify-isolation.sh`, Linux) et
//! `scripts/contract/fake_mcp.py` comme serveur stdio.
//!
//! 1. Les listes de skills et de toolsets répondent ensemble ; activer `demo` ne touche que les
//!    sessions suivantes ; le modèle lit le skill avec `skill_view`.
//! 2. Un serveur MCP : test (outils), activation, nouvelle session, appel `mcp__fake__echo` derrière
//!    sa carte, puis, 301 s plus tard sur l'horloge du test, le processus est arrêté (pas à 299 s).
//! 3. La mémoire écrite dans une session apparaît dans le prompt de la suivante, pas dans celui de
//!    la session en cours.
//! 4. `skills.reload` et `reload.mcp` par RPC.
//! 5. Les secrets de test (`.env`) ne sortent dans aucun octet : trames WebSocket, corps REST,
//!    requêtes au modèle, messages stockés, journal.
#![cfg(unix)]

mod mcp_support;
mod support;

use std::path::Path;
use std::time::Duration;

use mcp_support::*;
use serde_json::{json, Value};
use support::{
    call, create, find, is_card, is_event, is_idle, offered, read_until, send, text, tool_call,
    tool_result, Client,
};

fn write_skill(home: &Path, name: &str, desc: &str, body: &str) {
    let d = home.join("skills").join(name);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {desc}\n---\n# {name}\n{body}\n"),
    )
    .unwrap();
}

async fn submit(c: &mut Client, id: i64, rt: &str, prompt: &str) {
    send(
        c,
        id,
        "prompt.submit",
        json!({"session_id": rt, "text": prompt}),
    )
    .await;
}

async fn respond_once(c: &mut Client, rt: &str, card: &Value) -> Vec<Value> {
    send(
        c,
        3,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": card["params"]["request_id"]}),
    )
    .await;
    read_until(c, is_idle).await
}

/// Le texte de tous les messages `system` d'une requête au modèle.
fn system_text(req: &Value) -> String {
    req["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "system")
        .map(|m| m["content"].as_str().unwrap_or_default().to_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

fn stored_json(rec: &neo_store::SessionRecord) -> String {
    format!("{}{}", rec.tools_json, rec.mcp_tools_json)
}

#[tokio::test]
async fn skills_and_toolsets_answer_together_and_a_session_reads_the_skill() {
    let srv = start(
        vec![
            (
                "turn-skill",
                vec![
                    tool_call("s", "skill_view", json!({"name": "demo"})),
                    text("skill read"),
                ],
            ),
            ("turn-off", vec![text("nothing")]),
        ],
        |_| {},
    )
    .await;
    write_skill(&srv.home(), "demo", "A demo skill.", "Corps du skill demo.");
    let mut c = ws(&srv).await;
    // Un skill posé sur le disque entre au catalogue par `skills.reload` (`/reload-skills`).
    let r = call(&mut c, 5, "skills.reload", json!({})).await;
    assert_eq!(r["result"]["result"]["total"], 1, "{r}");
    // Les deux listes, en même temps.
    let (skills, toolsets) = tokio::join!(
        srv.send("GET", "/api/skills", None),
        srv.send("GET", "/api/tools/toolsets", None)
    );
    assert_eq!(skills.0, 200);
    assert_eq!(toolsets.0, 200);
    let rows = skills.1.as_array().expect("bare array");
    assert!(rows.iter().any(|r| r["name"] == "demo"), "{rows:?}");
    let sets: Vec<&str> = toolsets
        .1
        .as_array()
        .expect("bare array")
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert!(
        sets.contains(&"skills") && sets.contains(&"memory"),
        "{sets:?}"
    );

    // Désactivé : une session créée alors n'a ni index ni outils de skills.
    let (_, r) = srv
        .send(
            "PUT",
            "/api/skills/toggle",
            Some(json!({"name": "demo", "enabled": false})),
        )
        .await;
    assert_eq!(r["enabled"], false, "{r}");
    let (rt_off, _) = create(&mut c).await;
    submit(&mut c, 2, &rt_off, "turn-off").await;
    read_until(&mut c, is_idle).await;
    let off = &srv.fake.requests_for("turn-off")[0];
    assert!(!offered(off).contains(&"skill_view".to_owned()), "{off}");
    assert!(!system_text(off).contains("demo: A demo skill."));

    // Activé : la session suivante voit l'index, l'outil, et lit le contenu.
    let (_, r) = srv
        .send(
            "PUT",
            "/api/skills/toggle",
            Some(json!({"name": "demo", "enabled": true})),
        )
        .await;
    assert_eq!(r["enabled"], true, "{r}");
    let (rt, _) = create(&mut c).await;
    submit(&mut c, 3, &rt, "turn-skill").await;
    let frames = read_until(&mut c, is_idle).await;
    let first = &srv.fake.requests_for("turn-skill")[0];
    assert!(offered(first).contains(&"skill_view".to_owned()));
    assert!(system_text(first).contains("demo: A demo skill."));
    let out = tool_result(&frames);
    let r: Value = serde_json::from_str(out["output"].as_str().expect("output text")).unwrap();
    assert_eq!(r["success"], true, "{r}");
    assert!(
        r["content"]
            .as_str()
            .unwrap()
            .contains("Corps du skill demo."),
        "{r}"
    );
}

#[tokio::test]
async fn an_mcp_server_is_tested_enabled_called_through_a_card_and_stopped_when_idle() {
    let srv = start(
        vec![(
            "turn-mcp",
            vec![
                tool_call("m", "mcp__fake__echo", json!({"text": "hello e2e"})),
                text("done"),
            ],
        )],
        |_| {},
    )
    .await;
    // Le test montre les outils.
    let (s, t) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    assert_eq!(s, 200);
    assert_eq!(t["ok"], true, "{t}");
    let names: Vec<&str> = t["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"echo"), "{t}");
    // Activation (hors-ligne puis en ligne : l'état se lit vraiment).
    let (_, r) = srv
        .send(
            "PUT",
            "/api/mcp/servers/fake/enabled",
            Some(json!({"enabled": false})),
        )
        .await;
    assert_eq!(r["enabled"], false, "{r}");
    let mcp = srv.mcp.clone();
    eventually("server stopped by the toggle", || mcp.live_count() == 0).await;
    let (_, r) = srv
        .send(
            "PUT",
            "/api/mcp/servers/fake/enabled",
            Some(json!({"enabled": true})),
        )
        .await;
    assert_eq!(r["enabled"], true, "{r}");
    // Activer ne lance rien ; le test précédent a figé l'offre, la session suivante la voit.
    let (_, t) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    assert_eq!(t["ok"], true, "{t}");
    let mut c = ws(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let rec = srv
        .state
        .store
        .get_session(&neo_store::SessionId(stored))
        .await
        .unwrap();
    assert!(stored_json(&rec).contains("mcp__fake__echo"));

    submit(&mut c, 2, &rt, "turn-mcp").await;
    let mut before = read_until(&mut c, is_card).await;
    let card = before.pop().unwrap();
    assert_eq!(card["params"]["pattern_key"], "mcp__fake__echo", "{card}");
    // Rien n'a été exécuté avant la réponse : aucun `tool.complete` n'est encore passé.
    assert!(!before.iter().any(|f| is_event(f, "tool.complete")));
    let mut frames = before;
    frames.extend(respond_once(&mut c, &rt, &card).await);
    let done = find(&frames, |f| is_event(f, "tool.complete"));
    assert_eq!(done["params"]["payload"]["name"], "mcp__fake__echo");
    assert_eq!(done["params"]["payload"]["result"]["result"], "hello e2e");
    assert_eq!(srv.mcp.live_count(), 1, "the call keeps its server alive");

    // 301 s plus tard, sur l'horloge du test : arrêté ; 299 s : encore vivant.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(299)).await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert_eq!(srv.mcp.live_count(), 1, "still alive at 299 s");
    tokio::time::advance(Duration::from_secs(2)).await;
    tokio::time::resume();
    let mcp = srv.mcp.clone();
    eventually("idle server stopped after 301 s", || mcp.live_count() == 0).await;
}

#[tokio::test]
async fn a_memory_written_in_a_turn_reaches_the_next_prompt_only() {
    let fact = "the e2e fact is zircon";
    let srv = start(
        vec![
            (
                "turn-remember",
                vec![
                    tool_call(
                        "r",
                        "memory",
                        json!({"target": "memory",
                               "operations": [{"action": "add", "content": fact}]}),
                    ),
                    text("remembered"),
                ],
            ),
            ("turn-recall", vec![text("recalled")]),
        ],
        |_| {},
    )
    .await;
    let mut c = ws(&srv).await;
    let (rt1, _) = create(&mut c).await;
    submit(&mut c, 2, &rt1, "turn-remember").await;
    let frames = read_until(&mut c, is_idle).await;
    assert!(!frames.iter().any(is_card), "write_approval is off");
    // Le résultat de l'outil `memory` est un texte JSON dans `output`.
    let r = tool_result(&frames);
    let out: Value = serde_json::from_str(r["output"].as_str().expect("output text")).unwrap();
    assert_eq!(out["success"], true, "{r}");
    let on_disk = std::fs::read_to_string(srv.home().join("memories/MEMORY.md")).unwrap();
    assert!(on_disk.contains(fact), "{on_disk}");

    // Nouvelle session : le prompt vu par le modèle contient l'entrée.
    let (rt2, _) = create(&mut c).await;
    submit(&mut c, 3, &rt2, "turn-recall").await;
    read_until(&mut c, is_idle).await;
    let new = &srv.fake.requests_for("turn-recall")[0];
    assert!(system_text(new).contains(fact), "{}", system_text(new));
    // La session en cours n'a jamais changé de prompt (figé à sa création), tour de l'outil compris.
    let old = srv.fake.requests_for("turn-remember");
    assert_eq!(old.len(), 2, "tool call then its follow-up");
    for req in &old {
        assert!(!system_text(req).contains(fact), "frozen prompt changed");
    }
}

#[tokio::test]
async fn reload_rpcs_and_no_secret_in_any_recorded_traffic() {
    let srv = start(
        vec![(
            "turn-env",
            vec![tool_call("e", "mcp__fake__env", json!({})), text("done")],
        )],
        |c| c.mcp_servers.get_mut("fake").unwrap().require_approval = false,
    )
    .await;
    write_skill(&srv.home(), "demo", "A demo skill.", "body");
    // Tout ce que le test voit passe par ici.
    let mut traffic: Vec<(String, Vec<u8>)> = Vec::new();
    let mut note =
        |what: &str, v: &Value| traffic.push((what.to_owned(), v.to_string().into_bytes()));

    let (_, v) = srv.send("GET", "/api/mcp/servers", None).await;
    note("GET /api/mcp/servers", &v);
    let listed = v.to_string();
    assert!(
        listed.contains("\"fake\"") && listed.contains("\"gh\""),
        "{listed}"
    );
    let (_, v) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    assert_eq!(v["ok"], true, "{v}");
    note("POST test fake", &v);
    // Le serveur en panne et le HTTP injoignable (en-tête porteur d'un secret).
    for name in ["gh", "broken"] {
        let (_, v) = srv
            .send("POST", &format!("/api/mcp/servers/{name}/test"), None)
            .await;
        assert_eq!(v["ok"], false, "{v}");
        note(&format!("POST test {name}"), &v);
    }

    let mut c = ws(&srv).await;
    let (rt, stored) = create(&mut c).await;
    submit(&mut c, 2, &rt, "turn-env").await;
    let frames = read_until(&mut c, is_idle).await;
    // Le secret était bien dans l'environnement du serveur : la sortie est expurgée.
    let out = tool_result(&frames)["result"].as_str().unwrap().to_owned();
    assert!(out.contains("API_KEY=***"), "{out}");
    for f in &frames {
        note("ws frame", f);
    }

    // skills.reload : un vrai delta (le premier amène `demo`, le second seulement le nouveau).
    let r = call(&mut c, 9, "skills.reload", json!({})).await;
    assert_eq!(r["result"]["result"]["total"], 1, "{r}");
    write_skill(&srv.home(), "added-later", "Added while running.", "body");
    let r = call(&mut c, 10, "skills.reload", json!({})).await;
    note("skills.reload", &r);
    let res = &r["result"]["result"];
    assert_eq!(
        res["added"],
        json!([{"name": "added-later", "description": "Added while running."}]),
        "{r}"
    );
    assert_eq!(res["unchanged"], json!(["demo"]));
    assert_eq!(res["total"], 2);
    assert_eq!(res["commands"], 2);

    // mcp.servers.list par RPC.
    let r = call(&mut c, 11, "mcp.servers.list", json!({})).await;
    note("mcp.servers.list", &r);
    assert!(r["result"].to_string().contains("fake"), "{r}");

    // reload.mcp : arrête tout serveur vivant, répond toujours `reloaded` et 12 hex.
    assert_eq!(srv.mcp.live_count(), 1);
    let r = call(&mut c, 12, "reload.mcp", json!({})).await;
    note("reload.mcp", &r);
    assert_eq!(r["result"]["status"], "reloaded", "{r}");
    let rev = r["result"]["loaded_rev"].as_str().unwrap();
    assert!(
        rev.len() == 12 && rev.bytes().all(|b| b.is_ascii_hexdigit()),
        "{r}"
    );
    let mcp = srv.mcp.clone();
    eventually("reload.mcp stops the live servers", || {
        mcp.live_count() == 0
    })
    .await;

    // Les messages stockés.
    let (_, msgs) = srv
        .send("GET", &format!("/api/sessions/{stored}/messages"), None)
        .await;
    note("stored messages", &msgs);

    // Le balayage : rien n'a été relevé pour rien (le trafic existe), puis aucun secret.
    assert!(traffic.len() >= 10, "{} captured items", traffic.len());
    let requests = srv.fake.requests();
    assert!(requests.len() >= 2, "the model saw the turn");
    let logs = srv.logs();
    for (what, bytes) in &traffic {
        assert_no_secret(what, bytes);
    }
    for req in &requests {
        assert_no_secret("llm request", req.to_string().as_bytes());
    }
    for l in &logs {
        assert_no_secret("log", l.as_bytes());
    }
    // La config n'a pas été réécrite avec une valeur résolue.
    srv.assert_config_unchanged();
    // Garde : le balayage reconnaît bien un secret (il ne passe pas à vide).
    assert!(std::panic::catch_unwind(|| assert_no_secret("canary", API_KEY.as_bytes())).is_err());
}
