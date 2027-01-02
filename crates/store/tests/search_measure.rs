//! The figures of the search in past conversations (#161): a fixed set of questions in French and English, and its
//! speed on a large history. The speed test is run by hand:
//! `cargo test --release -p neo-store --test search_measure -- --ignored --nocapture`.

use neo_store::{NewMessage, NewSession, Role, SearchQuery, SessionId, Store};

/// One conversation each: what was said, then what someone types later to find it again.
const SET: &[(&str, &str)] = &[
    // French: accents, plurals, endings.
    (
        "L'échéance du contrat Dupont tombe le 3 mars.",
        "echeance contrats",
    ),
    (
        "Les factures impayées du trimestre sont listées ici.",
        "facture impayee",
    ),
    (
        "Nous préparons la réunion du comité d'entreprise.",
        "reunions comite",
    ),
    (
        "Le déménagement des serveurs est prévu samedi.",
        "demenagement serveur",
    ),
    (
        "Voici les congés restants de chaque salarié.",
        "conge salaries",
    ),
    (
        "La sauvegarde nocturne a échoué avec le code E1042.",
        "E1042",
    ),
    (
        "Rédiger une lettre de relance pour le fournisseur Martin.",
        "relances fournisseurs",
    ),
    (
        "Le budget prévisionnel de l'année dépasse de 4 %.",
        "budgets previsionnels",
    ),
    (
        "Mise à jour des mots de passe de la messagerie.",
        "mot de passe messagerie",
    ),
    (
        "Les candidatures reçues pour le poste de comptable.",
        "candidature comptable",
    ),
    // English: plurals, endings.
    (
        "The invoices of the quarter are still unpaid.",
        "invoice unpaid",
    ),
    (
        "We are deploying the new release on Friday.",
        "deploy releases",
    ),
    (
        "The customer asked for a refund of the licences.",
        "customers refunds licence",
    ),
    (
        "The backup failed with error ENOSPC on the build host.",
        "ENOSPC",
    ),
    ("Meeting notes about the hiring plan.", "meetings hire"),
    (
        "The certificate of the gateway expires next week.",
        "certificates expiring gateway",
    ),
    ("Order 7781-B was shipped to the warehouse.", "7781-B"),
    ("Training sessions for the new interns.", "train intern"),
    (
        "Translation of the privacy policy into German.",
        "translate policies",
    ),
    (
        "The dashboard shows a spike of requests.",
        "dashboards spikes request",
    ),
];

fn new_session() -> NewSession {
    NewSession {
        model: "m".into(),
        system_prompt: "sys".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    }
}

fn msg(role: Role, content: &str) -> NewMessage {
    NewMessage {
        role,
        content: content.into(),
        tool_calls_json: None,
        tool_call_id: None,
        interrupted: false,
        display_kind: None,
    }
}

/// Endings the search does not relate yet (`hiring`/`hire`, `translation`/`translate`): 18 of 20 are found.
const KNOWN_MISSES: &[&str] = &["meetings hire", "translate policies"];

async fn first(store: &Store, query: &str) -> Option<String> {
    let q = SearchQuery {
        query,
        limit: 5,
        ..SearchQuery::default()
    };
    let page = store.search_messages(q).await.unwrap();
    page.hits.first().map(|h| h.session_id.clone())
}

async fn filled(filler: usize) -> (tempfile::TempDir, Store, Vec<SessionId>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut ids = Vec::new();
    for (said, _) in SET {
        let s = store.create_session(new_session()).await.unwrap().id;
        store
            .append_message(&s, msg(Role::User, said))
            .await
            .unwrap();
        ids.push(s);
    }
    let words = [
        "alpha", "rapport", "server", "client", "projet", "update", "note", "table", "équipe",
    ];
    let mut session = None;
    for i in 0..filler {
        if i % 100 == 0 {
            session = Some(store.create_session(new_session()).await.unwrap().id);
        }
        let text = (0..12)
            .map(|k| words[(i * 7 + k * 3) % words.len()])
            .collect::<Vec<_>>()
            .join(" ");
        store
            .append_message(session.as_ref().unwrap(), msg(Role::Assistant, &text))
            .await
            .unwrap();
    }
    (dir, store, ids)
}

#[tokio::test]
async fn the_set_finds_its_conversations_first() {
    let (_dir, store, ids) = filled(500).await;
    let mut missed = Vec::new();
    for ((_, asked), id) in SET.iter().zip(&ids) {
        if first(&store, asked).await.as_deref() != Some(&id.0) {
            missed.push(*asked);
        }
    }
    assert_eq!(missed, KNOWN_MISSES, "not found first");
}

#[tokio::test]
#[ignore = "a measure, run by hand"]
async fn speed_on_a_hundred_thousand_messages() {
    let (_dir, store, _) = filled(100_000).await;
    let mut ms: Vec<f64> = Vec::new();
    for _ in 0..5 {
        for (_, asked) in SET {
            let start = std::time::Instant::now();
            first(&store, asked).await;
            ms.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        // A word nearly every message holds: the worst case.
        let start = std::time::Instant::now();
        first(&store, "rapport").await;
        println!(
            "common word: {:.0} ms",
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
    ms.sort_by(f64::total_cmp);
    println!(
        "median {:.1} ms, 95th percentile {:.1} ms, slowest {:.1} ms",
        ms[ms.len() / 2],
        ms[ms.len() * 95 / 100],
        ms[ms.len() - 1]
    );
}
