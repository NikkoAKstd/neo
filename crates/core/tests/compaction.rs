//! Compression du contexte : seuil, coupure, paires appel/résultat, résumé itératif, échec du
//! résumé, anti-boucle. Cas portés de `tests/agent/test_context_compressor.py` et voisins.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::stream::{self, BoxStream};
use neo_core::context::*;
use neo_core::llm::{ChatRequest, LlmChunk, LlmError, LlmProvider};
use neo_core::{
    Agent, AgentEvent, CompactionNote, CompressOutcome, CompressParams, ContextConfig,
    ContextResolver, HistoryMessage, NewHistoryMessage, NoInteraction, RepoError, SessionRepo,
    SessionSnapshot, StoredUsage, ToolRegistry, UsageUpdate,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn hm(role: &str, c: &str) -> HistoryMessage {
    HistoryMessage {
        role: role.into(),
        content: c.into(),
        interrupted: false,
        display_kind: None,
        tool_calls_json: None,
        tool_call_id: None,
    }
}
fn calls(id: &str) -> HistoryMessage {
    let mut m = hm("assistant", "");
    m.tool_calls_json = Some(format!(
        r#"[{{"id":"{id}","type":"function","function":{{"name":"t","arguments":"{{}}"}}}}]"#
    ));
    m
}
fn tool(id: &str, c: &str) -> HistoryMessage {
    let mut m = hm("tool", c);
    m.tool_call_id = Some(id.into());
    m
}
fn cut(rows: &[HistoryMessage], n: usize, split: bool, budget: u64) -> Option<usize> {
    plan_cut(
        rows,
        &CutParams {
            protect_last_turns: n,
            allow_split: split,
            tail_budget_tokens: budget,
        },
    )
}

// ---------------------------------------------------------------- seuil

#[test]
fn threshold_cases() {
    // test_compression_small_ctx_threshold_floor / test_threshold_floor_capped_at_85_percent_of_window
    assert_eq!(threshold_tokens(128_000, None, 0.5), 64_000);
    assert_eq!(threshold_tokens(200_000, None, 0.5), 100_000);
    assert_eq!(threshold_tokens(1_000_000, None, 0.5), 500_000);
    // petite fenêtre : le plancher de 64 000 est plafonné à 85 %
    assert_eq!(threshold_tokens(8_000, None, 0.5), 6_800);
    assert_eq!(threshold_tokens(64_000, None, 0.5), 54_400);
    // la sortie réservée réduit la fenêtre d'entrée
    assert_eq!(threshold_tokens(200_000, Some(100_000), 0.9), 90_000);
    // un pourcentage ≥ fenêtre n'est jamais atteignable : 85 %
    assert!(threshold_tokens(100_000, None, 0.95) < 100_000);
    // le plancher relève un pourcentage bas sur une fenêtre moyenne
    assert_eq!(threshold_tokens(128_000, None, 0.1), 64_000);
}

#[test]
fn settings_are_validated() {
    assert!(CompressionSettings::default().validate().is_ok());
    for (t, p, m) in [
        (0.05, 2, 8),
        (0.99, 2, 8),
        (f64::NAN, 2, 8),
        (0.5, 0, 8),
        (0.5, 21, 8),
        (0.5, 2, 1),
        (0.5, 2, 201),
    ] {
        let s = CompressionSettings {
            enabled: true,
            threshold: t,
            protect_last_turns: p,
            min_messages_between: m,
            resume_idle_minutes: 0,
            prune_tool_results: true,
        };
        assert!(s.validate().is_err(), "{t} {p} {m}");
    }
}

// ---------------------------------------------------------------- coupure

#[test]
fn cut_keeps_the_last_turns_and_needs_two_head_rows() {
    // TestTurnPairPreservation / manuel : 3 tours -> garde les 2 derniers
    let rows: Vec<_> = (1..=3)
        .flat_map(|i| {
            [
                hm("user", &format!("q{i}")),
                hm("assistant", &format!("a{i}")),
            ]
        })
        .collect();
    assert_eq!(cut(&rows, 2, false, 0), Some(2));
    assert_eq!(cut(&rows[..2], 2, false, 0), None); // un seul tour
    assert_eq!(cut(&rows[..4], 2, false, 0), None); // rien (0 ligne) avant le 1er tour gardé
    assert_eq!(cut(&rows, 1, false, 0), Some(4));
    assert_eq!(cut(&rows, 5, false, 0), None);
}

#[test]
fn hidden_summary_does_not_count_as_a_turn() {
    let mut s = hm("user", &format!("{SUMMARY_HEADER}\n\nold"));
    s.display_kind = Some("hidden".into());
    let rows = vec![
        s,
        hm("user", "q1"),
        hm("assistant", "a1"),
        hm("user", "q2"),
        hm("assistant", "a2"),
    ];
    assert_eq!(cut(&rows, 2, false, 0), None); // head = 1 ligne seulement
    assert_eq!(cut(&rows, 1, false, 0), Some(3));
}

#[test]
fn a_cut_never_splits_a_call_from_its_result() {
    // test_compressor_tail_cut_tool_pair_floor : coupure au budget, en plein tour
    let mut rows = vec![hm("user", "do it")];
    for i in 0..6 {
        rows.push(calls(&format!("c{i}")));
        rows.push(tool(&format!("c{i}"), &"x".repeat(2000)));
    }
    rows.push(hm("assistant", "done"));
    for budget in [1u64, 400, 700, 1200, 3000] {
        let c = cut(&rows, 1, true, budget).expect("a cut");
        assert!(
            rows[c].role != "tool",
            "budget {budget}: cut on a tool row {c}"
        );
        // si la coupure suit un appel, ses résultats sont dans la même moitié
        if c > 0 && rows[c - 1].tool_calls_json.is_some() {
            panic!("call at {} separated from its result at {c}", c - 1);
        }
        assert!(c >= 2, "head keeps at least two rows");
    }
}

#[test]
fn split_only_when_the_tail_is_too_heavy() {
    let rows: Vec<_> = (1..=4)
        .flat_map(|i| [hm("user", &format!("q{i}")), hm("assistant", "a")])
        .collect();
    // queue légère : coupure par tours même autorisée à couper en plein tour
    assert_eq!(cut(&rows, 2, true, 10_000), Some(4));
}

#[test]
fn summary_text_carries_the_active_request_when_the_user_row_is_summarized() {
    let head = vec![
        hm("user", "please refactor the parser"),
        hm("assistant", "ok"),
    ];
    let t = summary_text(" S ", &head, false);
    assert!(t.starts_with(SUMMARY_HEADER) && t.contains("please refactor the parser"));
    assert!(!summary_text("S", &head, true).contains("Active user request"));
    let long = "y".repeat(100_000);
    assert!(summary_text(&long, &head, true).chars().count() < MAX_SUMMARY_CHARS + 100);
}

#[test]
fn iterative_summary_reuses_the_previous_one() {
    // test_context_compressor_summary_continuity
    let mut s = hm(
        "user",
        &format!("{SUMMARY_HEADER}\n\nThe user wants a parser."),
    );
    s.display_kind = Some("hidden".into());
    let req = summary_messages(
        &[s, hm("user", "next"), hm("assistant", "ok")],
        Some("glass"),
    );
    let ask = &req[1].content;
    assert!(ask.contains("Previous summary: The user wants a parser."));
    assert!(ask.contains("merge it into the new summary") && ask.contains("glass"));
    let plain = summary_messages(&[hm("user", "a"), hm("assistant", "b")], None);
    assert!(!plain[1].content.contains("previous summary"));
    // les résultats d'outils sont réduits (400 caractères)
    let big = summary_messages(&[calls("1"), tool("1", &"z".repeat(5000))], None);
    assert!(big[1].content.chars().count() < 1000);
}

// ---------------------------------------------------------------- boucle d'agent

type Entry = (SessionSnapshot, Vec<HistoryMessage>, StoredUsage);

#[derive(Default)]
struct Repo {
    s: Mutex<HashMap<String, Entry>>,
}
impl Repo {
    fn seed(&self, system: &str, rows: Vec<HistoryMessage>) {
        let snap = SessionSnapshot {
            id: "s".into(),
            model: "m".into(),
            system_prompt: system.into(),
            tools: None,
            extra_tools: vec![],
            reasoning_effort: None,
            ..Default::default()
        };
        self.s
            .lock()
            .unwrap()
            .insert("s".into(), (snap, rows, StoredUsage::default()));
    }
    fn rows(&self) -> Vec<HistoryMessage> {
        self.s.lock().unwrap()["s"].1.clone()
    }
    fn usage(&self) -> StoredUsage {
        self.s.lock().unwrap()["s"].2
    }
}
#[async_trait::async_trait]
impl SessionRepo for Repo {
    async fn session(&self, id: &str) -> Result<SessionSnapshot, RepoError> {
        self.s
            .lock()
            .unwrap()
            .get(id)
            .map(|x| x.0.clone())
            .ok_or(RepoError::NotFound)
    }
    async fn history(&self, id: &str) -> Result<Vec<HistoryMessage>, RepoError> {
        self.s
            .lock()
            .unwrap()
            .get(id)
            .map(|x| x.1.clone())
            .ok_or(RepoError::NotFound)
    }
    async fn append(&self, id: &str, m: NewHistoryMessage) -> Result<i64, RepoError> {
        let mut g = self.s.lock().unwrap();
        let e = g.get_mut(id).ok_or(RepoError::NotFound)?;
        e.1.push(HistoryMessage {
            role: m.role,
            content: m.content,
            interrupted: m.interrupted,
            display_kind: m.display_kind,
            tool_calls_json: m.tool_calls_json,
            tool_call_id: m.tool_call_id,
        });
        Ok(e.1.len() as i64)
    }
    async fn compact_before(
        &self,
        id: &str,
        keep_from: usize,
        summary: String,
    ) -> Result<usize, RepoError> {
        let mut g = self.s.lock().unwrap();
        let e = g.get_mut(id).ok_or(RepoError::NotFound)?;
        let mut rows: Vec<HistoryMessage> = e.1.drain(..).collect();
        let tail = rows.split_off(keep_from);
        let removed = rows.len();
        let mut s = hm("user", &summary);
        s.display_kind = Some("hidden".into());
        e.1 = std::iter::once(s).chain(tail).collect();
        e.2.compressions += 1;
        e.2.anchor_rows = None;
        Ok(removed)
    }
    async fn usage_state(&self, id: &str) -> Result<Option<StoredUsage>, RepoError> {
        Ok(self.s.lock().unwrap().get(id).map(|x| x.2))
    }
    async fn record_usage(&self, id: &str, u: UsageUpdate) -> Result<(), RepoError> {
        let mut g = self.s.lock().unwrap();
        let e = g.get_mut(id).ok_or(RepoError::NotFound)?;
        e.2.input += u.prompt;
        e.2.output += u.completion;
        e.2.calls += 1;
        e.2.last_prompt = u.prompt;
        e.2.last_completion = u.completion;
        e.2.anchor_rows = Some(u.anchor_rows);
        Ok(())
    }
}

/// Modèle scripté : une réponse par appel, les requêtes sont gardées.
struct Llm {
    replies: Mutex<Vec<Result<(String, u32), LlmError>>>,
    seen: Arc<Mutex<Vec<ChatRequest>>>,
}
#[async_trait::async_trait]
impl LlmProvider for Llm {
    async fn stream(
        &self,
        req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        self.seen.lock().unwrap().push(req);
        let next = {
            let mut r = self.replies.lock().unwrap();
            if r.is_empty() {
                Ok(("fallback".into(), 10))
            } else {
                r.remove(0)
            }
        };
        let (text, prompt) = next?;
        Ok(Box::pin(stream::iter(vec![
            Ok(LlmChunk::ContentDelta(text)),
            Ok(LlmChunk::Usage {
                prompt,
                completion: 3,
                cost_nusd: 0,
                cached: 0,
            }),
        ])))
    }
}

struct Resolver(Option<ContextConfig>);
#[async_trait::async_trait]
impl ContextResolver for Resolver {
    async fn resolve(&self, _: &SessionSnapshot) -> Option<ContextConfig> {
        self.0.clone()
    }
}

fn cfg(window: u64) -> ContextConfig {
    ContextConfig {
        settings: CompressionSettings {
            min_messages_between: 2,
            ..Default::default()
        },
        window,
        max_output: None,
        summary_model: "aux".into(),
    }
}

fn big_history(turns: usize, chars: usize) -> Vec<HistoryMessage> {
    let mut v = Vec::new();
    for i in 0..turns {
        v.push(hm("user", &format!("question {i} {}", "w".repeat(chars))));
        v.push(hm("assistant", &format!("answer {i}")));
    }
    v.push(hm("user", "the last question"));
    v
}

struct Rig {
    agent: Agent,
    repo: Arc<Repo>,
    seen: Arc<Mutex<Vec<ChatRequest>>>,
    notes: Arc<Mutex<Vec<CompactionNote>>>,
}

fn rig(
    c: Option<ContextConfig>,
    replies: Vec<Result<(String, u32), LlmError>>,
    rows: Vec<HistoryMessage>,
) -> Rig {
    let repo = Arc::new(Repo::default());
    repo.seed("SYSTEM PROMPT of the profile", rows);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let notes = Arc::new(Mutex::new(Vec::new()));
    let n2 = notes.clone();
    let agent = Agent::new(
        Llm {
            replies: Mutex::new(replies),
            seen: seen.clone(),
        },
        repo.clone(),
        ToolRegistry::new(),
    )
    .with_context(Arc::new(Resolver(c)))
    .with_compaction_observer(Arc::new(move |n| n2.lock().unwrap().push(n.clone())))
    .with_failure_cooldown(Duration::from_secs(600));
    Rig {
        agent,
        repo,
        seen,
        notes,
    }
}

async fn turn(r: &Rig) -> (Vec<AgentEvent>, Result<(), String>) {
    let (tx, mut rx) = mpsc::channel(64);
    let run = r
        .agent
        .run_turn_persisted("s", CancellationToken::new(), tx, &NoInteraction);
    let col = async {
        let mut v = vec![];
        while let Some(e) = rx.recv().await {
            v.push(e)
        }
        v
    };
    let (res, ev) = tokio::join!(run, col);
    (ev, res.map(|_| ()).map_err(|e| e.to_string()))
}

fn roles(r: &ChatRequest) -> Vec<String> {
    r.messages.iter().map(|m| m.role.clone()).collect()
}

#[tokio::test]
async fn over_the_threshold_the_old_turns_are_summarized_before_the_call() {
    // test_above_threshold + auto summary
    let r = rig(
        Some(cfg(8_000)),
        vec![
            Ok(("THE SUMMARY".into(), 50)),
            Ok(("final answer".into(), 60)),
        ],
        big_history(10, 4000),
    );
    let (ev, res) = turn(&r).await;
    res.unwrap();
    assert!(ev.contains(&AgentEvent::Compacting));
    assert!(ev
        .iter()
        .any(|e| matches!(e, AgentEvent::Compacted { removed, .. } if *removed > 0)));
    let seen = r.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    // 1er appel : le résumé, avec le modèle auxiliaire, sans outils
    assert_eq!(seen[0].model, "aux");
    assert!(seen[0].tools.is_none());
    assert!(seen[0].messages[1]
        .content
        .starts_with("Conversation to summarize"));
    // 2e appel : message système intact en tête, résumé caché, derniers tours gardés
    let m = &seen[1].messages;
    assert_eq!(m[0].role, "system");
    assert_eq!(m[0].content, "SYSTEM PROMPT of the profile");
    assert!(m[1].content.starts_with(SUMMARY_HEADER) && m[1].content.contains("THE SUMMARY"));
    assert!(m.iter().any(|x| x.content == "the last question"));
    assert!(m.len() < 8, "history shrank: {}", m.len());
    assert_eq!(r.repo.usage().compressions, 1);
    assert!(matches!(
        r.notes.lock().unwrap()[0],
        CompactionNote::Done { .. }
    ));
    // le résumé est caché (relu par le modèle, pas affiché)
    assert_eq!(r.repo.rows()[0].display_kind.as_deref(), Some("hidden"));
}

#[tokio::test]
async fn short_sessions_are_never_touched() {
    // test_below_threshold
    let r = rig(
        Some(cfg(128_000)),
        vec![Ok(("ok".into(), 5))],
        big_history(3, 50),
    );
    let (ev, res) = turn(&r).await;
    res.unwrap();
    assert!(!ev.contains(&AgentEvent::Compacting));
    assert_eq!(r.seen.lock().unwrap().len(), 1);
    assert_eq!(r.repo.usage().compressions, 0);
}

#[tokio::test]
async fn disabled_or_unresolved_means_no_compression() {
    let r = rig(None, vec![Ok(("ok".into(), 5))], big_history(10, 4000));
    let (ev, _) = turn(&r).await;
    assert!(!ev.contains(&AgentEvent::Compacting));
    assert_eq!(r.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_failed_summary_does_not_block_the_turn_and_is_not_retried_at_once() {
    // TestSummaryFailureCooldown + TestAbortOnSummaryFailure (ici : le tour continue)
    let r = rig(
        Some(cfg(8_000)),
        vec![
            Err(LlmError::Network("boom secret-token".into())),
            Ok(("answer".into(), 9_000)),
        ],
        big_history(10, 4000),
    );
    let (ev, res) = turn(&r).await;
    res.unwrap();
    assert!(ev.contains(&AgentEvent::CompactionFailed));
    assert_eq!(r.repo.usage().compressions, 0);
    assert_eq!(r.repo.rows().len(), 22, "nothing was removed"); // 21 + la réponse
    let notes = r.notes.lock().unwrap().clone();
    assert_eq!(
        notes,
        vec![CompactionNote::Failed {
            session: "s".into(),
            class: "summary_call",
            cause: Some("network".into()),
        }]
    );
    // le journal ne porte aucun contenu
    assert!(!format!("{notes:?}").contains("secret-token"));
    // 2e tour tout de suite : pas de nouvelle tentative (refroidissement)
    r.repo
        .append(
            "s",
            NewHistoryMessage {
                role: "user".into(),
                content: "again".into(),
                interrupted: false,
                display_kind: None,
                tool_calls_json: None,
                tool_call_id: None,
            },
        )
        .await
        .unwrap();
    let before = r.seen.lock().unwrap().len();
    let (ev, _) = turn(&r).await;
    assert!(!ev.contains(&AgentEvent::Compacting));
    assert_eq!(r.seen.lock().unwrap().len(), before + 1);
}

#[tokio::test]
async fn an_empty_summary_changes_nothing() {
    let r = rig(
        Some(cfg(8_000)),
        vec![Ok(("   ".into(), 10)), Ok(("answer".into(), 9_000))],
        big_history(10, 4000),
    );
    let (ev, res) = turn(&r).await;
    res.unwrap();
    assert!(ev.contains(&AgentEvent::CompactionFailed));
    assert_eq!(r.repo.usage().compressions, 0);
}

#[tokio::test]
async fn the_real_usage_of_the_provider_anchors_the_estimate() {
    // test_real_provider_reading_wins_over_rough_estimate : l'historique est gros à l'estimation,
    // mais le fournisseur a dit 100 tokens pour la dernière requête (ancre sur ses 21 lignes).
    let rows = big_history(10, 4000);
    let n = rows.len();
    let r = rig(Some(cfg(8_000)), vec![Ok(("ok".into(), 5))], rows);
    r.repo.s.lock().unwrap().get_mut("s").unwrap().2 = StoredUsage {
        last_prompt: 100,
        last_completion: 3,
        anchor_rows: Some(n - 1),
        ..Default::default()
    };
    let (ev, res) = turn(&r).await;
    res.unwrap();
    assert!(
        !ev.contains(&AgentEvent::Compacting),
        "the provider's count is the reference"
    );
    // et l'usage de l'appel est enregistré (totaux et ancre)
    let u = r.repo.usage();
    assert_eq!((u.last_prompt, u.last_completion, u.calls), (5, 3, 1));
    assert_eq!(u.anchor_rows, Some(n));
}

#[tokio::test]
async fn compression_in_the_middle_of_a_long_tool_turn_keeps_pairs() {
    // un seul tour utilisateur, beaucoup de résultats d'outils : coupure en plein tour
    let mut rows = vec![hm("user", "investigate everything")];
    for i in 0..8 {
        rows.push(calls(&format!("c{i}")));
        rows.push(tool(&format!("c{i}"), &"r".repeat(6000)));
    }
    rows.push(calls("last"));
    rows.push(tool("last", "tail result"));
    let r = rig(
        Some(cfg(8_000)),
        vec![Ok(("S".into(), 20)), Ok(("final".into(), 30))],
        rows,
    );
    // dernière ligne : un message utilisateur est requis pour démarrer le tour
    r.repo
        .append(
            "s",
            NewHistoryMessage {
                role: "user".into(),
                content: "go on".into(),
                interrupted: false,
                display_kind: None,
                tool_calls_json: None,
                tool_call_id: None,
            },
        )
        .await
        .unwrap();
    let (ev, res) = turn(&r).await;
    res.unwrap();
    assert!(ev.iter().any(|e| matches!(e, AgentEvent::Compacted { .. })));
    // dans la requête finale, chaque résultat suit son appel
    let seen = r.seen.lock().unwrap();
    let last = seen.last().unwrap();
    let mut open: Vec<String> = vec![];
    for m in &last.messages {
        if let Some(c) = &m.tool_calls {
            open = c
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x["id"].as_str().unwrap().to_owned())
                .collect();
        }
        if m.role == "tool" {
            let id = m.tool_call_id.clone().unwrap();
            assert!(open.contains(&id), "orphan result {id}: {:?}", roles(last));
        }
    }
}

#[tokio::test]
async fn compress_session_is_the_shared_manual_path() {
    // session.compress : mêmes fonctions, coupure par tours seulement
    let rows: Vec<_> = (1..=3)
        .flat_map(|i| {
            [
                hm("user", &format!("q{i}")),
                hm("assistant", &format!("a{i}")),
            ]
        })
        .collect();
    let r = rig(None, vec![Ok(("manual summary".into(), 5))], rows);
    let p = CompressParams {
        summary_model: "aux",
        focus: Some("glass"),
        cut: CutParams {
            protect_last_turns: 2,
            allow_split: false,
            tail_budget_tokens: 0,
        },
    };
    let out = r.agent.compress_session("s", &p).await.unwrap();
    let CompressOutcome::Compressed(rep) = out else {
        panic!("{out:?}")
    };
    assert_eq!((rep.removed, rep.rows_after), (2, 5));
    assert!(r.seen.lock().unwrap()[0].messages[1]
        .content
        .contains("glass"));
    // un second appel immédiat : un seul tour avant le dernier -> rien à compresser
    let p1 = CompressParams {
        cut: CutParams {
            protect_last_turns: 3,
            ..p.cut
        },
        ..p
    };
    assert!(matches!(
        r.agent.compress_session("s", &p1).await.unwrap(),
        CompressOutcome::NothingToCompress
    ));
}

#[tokio::test]
async fn compression_is_bounded_per_turn_and_per_messages() {
    // anti-boucle : min_messages_between = 100 -> une seule compression même si le seuil reste dépassé
    let mut c = cfg(8_000);
    c.settings.min_messages_between = 100;
    let r = rig(
        Some(c),
        vec![
            Ok(("S".into(), 20_000)),
            Ok(("a".into(), 20_000)),
            Ok(("b".into(), 20_000)),
        ],
        big_history(10, 4000),
    );
    let (_, res) = turn(&r).await;
    res.unwrap();
    assert_eq!(r.repo.usage().compressions, 1);
    assert_eq!(r.seen.lock().unwrap().len(), 2);
}

/// Un hook qui ne note que `post_compact`.
#[derive(Default)]
struct Seen(Mutex<Vec<(String, bool, bool, usize)>>);

#[async_trait::async_trait]
impl neo_core::hooks::ToolHooks for Seen {
    async fn pre_tool_call(
        &self,
        _: &str,
        _: bool,
        _: &str,
        _: &str,
        _: &serde_json::Value,
        _: &CancellationToken,
    ) -> neo_core::hooks::PreVerdict {
        neo_core::hooks::PreVerdict::Allow
    }
    fn post_tool_call(
        &self,
        _: &str,
        _: bool,
        _: &str,
        _: &str,
        _: &serde_json::Value,
        _: &str,
        _: bool,
    ) {
    }
    fn turn_end(&self, _: &str, _: bool) {}
    fn session_start(&self, _: &str, _: &str) {}
    fn session_end(&self, _: &str, _: &str, _: neo_core::hooks::TurnEnd) {}
    fn post_compact(&self, session: &str, child: bool, n: &neo_core::hooks::CompactionInfo) {
        self.0
            .lock()
            .unwrap()
            .push((session.to_owned(), child, n.auto, n.removed));
    }
}

#[tokio::test]
async fn post_compact_fires_after_an_automatic_and_after_a_manual_compaction() {
    let hooks = Arc::new(Seen::default());
    // Automatique : au franchissement du seuil, pendant un tour.
    let mut r = rig(
        Some(cfg(8_000)),
        vec![
            Ok(("THE SUMMARY".into(), 50)),
            Ok(("final answer".into(), 60)),
        ],
        big_history(10, 4000),
    );
    r.agent = r.agent.with_hooks(hooks.clone());
    turn(&r).await.1.unwrap();
    {
        let got = hooks.0.lock().unwrap();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!((got[0].0.as_str(), got[0].1, got[0].2), ("s", false, true));
        assert!(got[0].3 > 0);
    }
    // Manuelle : `compress_session`, `auto` faux.
    let rows: Vec<_> = (1..=3)
        .flat_map(|i| {
            [
                hm("user", &format!("q{i}")),
                hm("assistant", &format!("a{i}")),
            ]
        })
        .collect();
    let mut r = rig(None, vec![Ok(("manual summary".into(), 5))], rows);
    let hooks = Arc::new(Seen::default());
    r.agent = r.agent.with_hooks(hooks.clone());
    let p = CompressParams {
        summary_model: "aux",
        focus: None,
        cut: CutParams {
            protect_last_turns: 2,
            allow_split: false,
            tail_budget_tokens: 0,
        },
    };
    r.agent.compress_session("s", &p).await.unwrap();
    let got = hooks.0.lock().unwrap();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(!got[0].2, "manual: auto is false");
}

struct Boot;

#[async_trait::async_trait]
impl neo_core::TurnContext for Boot {
    async fn context_for(&self, _: &str, _: &str) -> Option<String> {
        Some("BOOTSTRAP of a plugin".into())
    }
}

/// Le contexte de tour (donc le `bootstrap` d'un plugin) est dans le message système de CHAQUE requête,
/// avant comme après une compaction : c'est pourquoi aucune réinjection n'est nécessaire.
#[tokio::test]
async fn the_turn_context_is_still_in_the_system_message_after_a_compaction() {
    let mut r = rig(
        Some(cfg(8_000)),
        vec![
            Ok(("THE SUMMARY".into(), 50)),
            Ok(("final answer".into(), 60)),
        ],
        big_history(10, 4000),
    );
    r.agent = r.agent.with_turn_context(Arc::new(Boot));
    let (ev, res) = turn(&r).await;
    res.unwrap();
    assert!(ev.iter().any(|e| matches!(e, AgentEvent::Compacted { .. })));
    let seen = r.seen.lock().unwrap();
    let after = &seen[1].messages;
    assert_eq!(after[0].role, "system");
    assert!(
        after[0].content.contains("BOOTSTRAP of a plugin"),
        "{}",
        after[0].content
    );
    assert!(
        after[1].content.starts_with(SUMMARY_HEADER),
        "history was compacted"
    );
    // Et rien du bootstrap n'a été écrit dans l'historique (il ne peut donc pas être résumé).
    assert!(r
        .repo
        .rows()
        .iter()
        .all(|m| !m.content.contains("BOOTSTRAP")));
}

#[test]
fn a_summary_that_repeats_the_previous_header_is_not_shown_twice() {
    let t = summary_text(
        "[Summary of the earlier conversation]\n\n[Summary of the earlier conversation]\nBody",
        &[],
        true,
    );
    assert_eq!(
        t.matches("[Summary of the earlier conversation]").count(),
        1,
        "{t}"
    );
    assert!(t.ends_with("Body"), "{t}");
}

#[test]
fn resume_idle_minutes_is_off_by_default_and_bounded() {
    let mut s = CompressionSettings::default();
    assert_eq!(s.resume_idle_minutes, 0);
    s.resume_idle_minutes = 1440;
    assert!(s.validate().is_ok());
    s.resume_idle_minutes = 1441;
    assert!(s.validate().is_err());
}
