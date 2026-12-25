//! Compression du contexte dans la boucle de l'agent : la méthode partagée par `session.compress`
//! (manuelle) et la compression automatique avant chaque appel au modèle. La logique pure (seuil,
//! coupure, prompts) est dans [`crate::context`].

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{Agent, AgentEvent, HistoryMessage, RepoError, SessionSnapshot};
use crate::context::{
    estimate_row, plan_cut, plan_prune, prune_items, prune_items_of_rows, summary_messages,
    summary_text, tail_has_real_user, CompressionSettings, CutParams, PRUNE_FROM_THRESHOLD,
    TAIL_BUDGET_RATIO,
};
use crate::llm::{ChatMessage, LlmError};
use crate::tokens::MESSAGE_OVERHEAD_TOKENS;

/// Après un échec du résumé, pas de nouvelle tentative automatique de la session avant ce délai
/// (`_SUMMARY_FAILURE_COOLDOWN_SECONDS` de l'upstream).
pub const FAILURE_COOLDOWN: Duration = Duration::from_secs(600);
/// Sessions dont l'état de compression est gardé en mémoire.
const MAX_REMEMBERED_SESSIONS: usize = 256;

/// Ce que la boucle sait d'une session pour compresser : réglages, fenêtre, modèle du résumé.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextConfig {
    pub settings: CompressionSettings,
    /// Fenêtre de contexte du modèle de la session, en tokens.
    pub window: u64,
    /// Sortie maximale déclarée (réservée dans la fenêtre), si connue.
    pub max_output: Option<u64>,
    /// Modèle qui écrit le résumé (créneau auxiliaire `compression`, sinon le modèle de la session).
    pub summary_model: String,
}

/// Fournit la [`ContextConfig`] d'une session (config, profil, créneaux auxiliaires : côté serveur).
/// `None` : pas de compression automatique pour cette session.
#[async_trait::async_trait]
pub trait ContextResolver: Send + Sync {
    async fn resolve(&self, snap: &SessionSnapshot) -> Option<ContextConfig>;
}

/// Ce que la compression automatique fait savoir au journal. Jamais de contenu : un identifiant de
/// session, des nombres et une classe d'échec fixe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactionNote {
    Done {
        session: String,
        removed: usize,
        before_tokens: u64,
        after_tokens: u64,
    },
    Failed {
        session: String,
        class: &'static str,
        /// Pourquoi l'appel du résumé a échoué ([`LlmError::log_cause`] : vocabulaire fixe, sans corps
        /// ni URL), quand c'est le modèle qui a échoué.
        cause: Option<String>,
    },
    /// De vieux résultats d'outils ne sont plus relus par le modèle.
    Pruned {
        session: String,
        results: usize,
        before_tokens: u64,
        after_tokens: u64,
    },
}

pub type CompactionObserver = Arc<dyn Fn(&CompactionNote) + Send + Sync>;

#[derive(Debug)]
pub enum CompressError {
    Llm(LlmError),
    Repo(RepoError),
}

/// Réglages d'un appel de [`Agent::compress_session`].
#[derive(Debug, Clone, Copy)]
pub struct CompressParams<'a> {
    /// Modèle qui écrit le résumé.
    pub summary_model: &'a str,
    /// Sujet à privilégier (compression manuelle).
    pub focus: Option<&'a str>,
    pub cut: CutParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressReport {
    /// Lignes remplacées par le résumé.
    pub removed: usize,
    /// Lignes de l'historique après compression.
    pub rows_after: usize,
    /// Estimations (caractères) avant et après.
    pub before_tokens: u64,
    pub after_tokens: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressOutcome {
    Compressed(CompressReport),
    /// Pas assez de tours ou de messages à résumer.
    NothingToCompress,
    /// Le modèle a rendu un résumé vide : rien n'est modifié.
    EmptySummary,
}

#[derive(Default)]
struct SessionCompaction {
    /// Lignes de l'historique juste après la dernière compression (ou la dernière tentative sans
    /// rien à compresser).
    rows_after_last: Option<usize>,
    /// Compressions consécutives qui n'ont pas réduit la requête d'au moins 10 %.
    ineffective: u32,
    failed_at: Option<Instant>,
}

/// État de compression par session, borné (la plus anciennement utilisée est oubliée).
#[derive(Default)]
pub(super) struct CompactionMemory {
    by_session: HashMap<String, SessionCompaction>,
    order: VecDeque<String>,
}

impl CompactionMemory {
    fn entry(&mut self, session: &str) -> &mut SessionCompaction {
        if !self.by_session.contains_key(session) {
            if self.by_session.len() >= MAX_REMEMBERED_SESSIONS {
                if let Some(old) = self.order.pop_front() {
                    self.by_session.remove(&old);
                }
            }
            self.order.push_back(session.to_owned());
        }
        self.by_session.entry(session.to_owned()).or_default()
    }

    pub(super) fn forget(&mut self, session: &str) {
        if self.by_session.remove(session).is_some() {
            self.order.retain(|s| s != session);
        }
    }

    /// Pourquoi une compression automatique n'est pas permise maintenant (`None` : permise).
    fn blocked(
        &mut self,
        session: &str,
        rows_now: usize,
        min_between: usize,
        cooldown: Duration,
    ) -> Option<&'static str> {
        let s = self.by_session.get(session)?;
        if s.failed_at.is_some_and(|t| t.elapsed() < cooldown) {
            return Some("cooldown");
        }
        let since = rows_now.saturating_sub(s.rows_after_last?);
        if since < min_between {
            return Some("min_messages");
        }
        if s.ineffective >= 2 && since < min_between.saturating_mul(4) {
            return Some("ineffective");
        }
        None
    }
}

/// Résultat d'une tentative automatique.
pub(super) enum Auto {
    Compressed,
    Skipped,
    /// Annulé pendant le résumé : le tour s'arrête.
    Stop,
}

fn sum_rows(rows: &[HistoryMessage]) -> u64 {
    rows.iter().map(estimate_row).sum()
}

impl Agent {
    /// Le résumé des anciens tours remplace ces lignes par UN message caché que le modèle relit
    /// (méthode partagée de `session.compress` et de la compression automatique). Ne coupe jamais
    /// entre un appel d'outil et son résultat ; le message système n'est jamais touché.
    pub async fn compress_session(
        &self,
        session: &str,
        p: &CompressParams<'_>,
    ) -> Result<CompressOutcome, CompressError> {
        let rows = self
            .repo
            .history(session)
            .await
            .map_err(CompressError::Repo)?;
        let Some(cut) = plan_cut(&rows, &p.cut) else {
            return Ok(CompressOutcome::NothingToCompress);
        };
        match self
            .summarize_and_compact(session, &rows, cut, p, None)
            .await?
        {
            Some(r) => Ok(CompressOutcome::Compressed(r)),
            None => Ok(CompressOutcome::EmptySummary),
        }
    }

    /// `Ok(None)` : résumé vide, ou annulé.
    async fn summarize_and_compact(
        &self,
        session: &str,
        rows: &[HistoryMessage],
        cut: usize,
        p: &CompressParams<'_>,
        cancel: Option<&CancellationToken>,
    ) -> Result<Option<CompressReport>, CompressError> {
        let head = &rows[..cut];
        let ask = summary_messages(head, p.focus);
        let allowed = self.allowed_models(session);
        let call = self.complete_text_limited(p.summary_model, ask, allowed.as_deref());
        let summary = match cancel {
            Some(c) => tokio::select! {
                biased;
                _ = c.cancelled() => return Ok(None),
                r = call => r,
            },
            None => call.await,
        }
        .map_err(CompressError::Llm)?;
        if summary.trim().is_empty() {
            return Ok(None);
        }
        if !self.child {
            if let Some(tc) = &self.turn_context {
                tc.pre_compress(session, cut).await;
            }
        }
        let text = summary_text(&summary, head, tail_has_real_user(&rows[cut..]));
        let summary_tokens = MESSAGE_OVERHEAD_TOKENS + crate::tokens::estimate_text(&text);
        let removed = self
            .repo
            .compact_before(session, cut, text)
            .await
            .map_err(CompressError::Repo)?;
        let report = CompressReport {
            removed,
            rows_after: (rows.len() + 1).saturating_sub(removed),
            before_tokens: sum_rows(rows),
            after_tokens: sum_rows(&rows[cut..]) + summary_tokens,
        };
        // `post_compact` (informatif) : des comptes, jamais le résumé. `cancel` n'existe que pour la
        // compression automatique d'un tour.
        if let Some(h) = &self.hooks {
            h.post_compact(
                session,
                self.child,
                &crate::hooks::CompactionInfo {
                    removed: report.removed,
                    before_tokens: report.before_tokens,
                    after_tokens: report.after_tokens,
                    auto: cancel.is_some(),
                },
            );
        }
        Ok(Some(report))
    }

    /// Compression automatique avant un appel au modèle (la requête estimée atteint le seuil).
    /// Ne fait jamais échouer le tour : un résumé impossible est journalisé (sans contenu) et le tour
    /// continue sans compresser.
    pub(super) async fn auto_compress(
        &self,
        session: &str,
        cfg: &ContextConfig,
        threshold: u64,
        cancel: &CancellationToken,
        events: &mpsc::Sender<AgentEvent>,
    ) -> Auto {
        let Ok(rows) = self.repo.history(session).await else {
            return Auto::Skipped;
        };
        let blocked = self.compaction.lock().unwrap().blocked(
            session,
            rows.len(),
            cfg.settings.min_messages_between,
            self.failure_cooldown,
        );
        if blocked.is_some() {
            return Auto::Skipped;
        }
        let cut_params = CutParams {
            protect_last_turns: cfg.settings.protect_last_turns,
            allow_split: true,
            tail_budget_tokens: (threshold as f64 * TAIL_BUDGET_RATIO) as u64,
        };
        let Some(cut) = plan_cut(&rows, &cut_params) else {
            // Rien à résumer (queue trop lourde, ou trop peu de tours) : pas de nouvelle tentative
            // avant `min_messages_between` messages de plus.
            self.compaction
                .lock()
                .unwrap()
                .entry(session)
                .rows_after_last = Some(rows.len());
            return Auto::Skipped;
        };
        if let super::Sent::Stop = Self::send(events, cancel, AgentEvent::Compacting).await {
            return Auto::Stop;
        }
        let params = CompressParams {
            summary_model: &cfg.summary_model,
            focus: None,
            cut: cut_params,
        };
        let done = self
            .summarize_and_compact(session, &rows, cut, &params, Some(cancel))
            .await;
        if cancel.is_cancelled() {
            return Auto::Stop;
        }
        match done {
            Ok(Some(r)) => {
                {
                    let mut mem = self.compaction.lock().unwrap();
                    let s = mem.entry(session);
                    s.rows_after_last = Some(r.rows_after);
                    s.failed_at = None;
                    // Réduction de moins de 10 % : compression « inefficace » (anti-boucle).
                    if r.after_tokens * 10 >= r.before_tokens * 9 {
                        s.ineffective += 1;
                    } else {
                        s.ineffective = 0;
                    }
                }
                self.note(CompactionNote::Done {
                    session: session.to_owned(),
                    removed: r.removed,
                    before_tokens: r.before_tokens,
                    after_tokens: r.after_tokens,
                });
                let _ = Self::send(
                    events,
                    cancel,
                    AgentEvent::Compacted {
                        removed: r.removed,
                        before_tokens: r.before_tokens,
                        after_tokens: r.after_tokens,
                    },
                )
                .await;
                Auto::Compressed
            }
            failed => {
                let (class, cause) = match &failed {
                    Ok(_) => ("empty_summary", None),
                    Err(CompressError::Llm(e)) => ("summary_call", Some(e.log_cause())),
                    Err(CompressError::Repo(_)) => ("storage", None),
                };
                {
                    let mut mem = self.compaction.lock().unwrap();
                    let s = mem.entry(session);
                    s.failed_at = Some(Instant::now());
                    s.rows_after_last = Some(rows.len());
                }
                self.note(CompactionNote::Failed {
                    session: session.to_owned(),
                    class,
                    cause,
                });
                // Le tour continue sans compresser ; la fin du « compacting » de l'app.
                let _ = Self::send(events, cancel, AgentEvent::CompactionFailed).await;
                Auto::Skipped
            }
        }
    }

    /// Retire de ce que le modèle relit un paquet de vieux résultats d'outils, s'il y en a assez pour
    /// que cela rapporte ([`plan_prune`]). `body` : la requête en cours, sans le message système ; elle
    /// décide, pour ne relire l'historique que lorsqu'il y a de quoi faire. Un échec ne gêne pas le tour.
    pub(super) async fn prune_results(
        &self,
        session: &str,
        body: &[ChatMessage],
        threshold: u64,
    ) -> bool {
        // La taille n'est estimée que là où elle compte.
        if threshold < PRUNE_FROM_THRESHOLD || plan_prune(&prune_items(body), threshold).is_none() {
            return false;
        }
        let Ok(rows) = self.repo.history(session).await else {
            return false;
        };
        let Some(old) = plan_prune(&prune_items_of_rows(&rows), threshold) else {
            return false;
        };
        if !matches!(self.repo.prune_results(session, &old).await, Ok(n) if n > 0) {
            return false;
        }
        let before_tokens = sum_rows(&rows);
        let freed: u64 = old.iter().map(|&i| estimate_row(&rows[i])).sum();
        let left: u64 = old
            .iter()
            .map(|&i| crate::tokens::estimate_text(&crate::context::pruned_text(&rows[i].content)))
            .sum();
        self.note(CompactionNote::Pruned {
            session: session.to_owned(),
            results: old.len(),
            before_tokens,
            after_tokens: before_tokens - freed + left,
        });
        true
    }

    fn note(&self, n: CompactionNote) {
        if let Some(o) = &self.observer {
            o(&n);
        }
    }
}
