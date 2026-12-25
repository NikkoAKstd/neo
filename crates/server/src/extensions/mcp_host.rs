//! Les requêtes qu'un serveur MCP envoie PENDANT un appel d'outil : élicitation
//! et sampling. Le serveur hôte répond par une carte dans la session de l'appel ;
//! la réponse ne revient qu'au serveur qui a demandé (le gestionnaire est lié au client de CET
//! appel, voir `McpClient::call_tool_with`).
//!
//! Règles communes : désactivé par défaut (par serveur, `mcp_servers.<nom>.elicitation` /
//! `.sampling`) ; aucune réponse automatique positive ; sans humain (run cron ou Kanban, sous-agent,
//! client absent) : refus ; tout texte du serveur est nettoyé ; aucun secret ni contenu au journal.

use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use neo_core::llm::ChatMessage;
use neo_core::{ApprovalDecision, ApprovalSpec, Question, TurnInteraction};
use neo_extensions::mcp::{
    parse_elicitation, parse_sampling, McpHost, SamplingLimiter, SamplingSettings, ServerRequests,
};
use neo_store::config::Config;
use neo_store::{SessionId, Store};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::agent_tools::AgentLink;
use crate::aux_model::{resolve_model_for, session_allowed, ModelQuery};
use crate::log::Logger;
use crate::methods::approvals::ServerInteraction;

/// Réponses refusées d'une élicitation, redemandées au plus une fois.
const ELICIT_ATTEMPTS: usize = 2;
const QUESTION_MAX: usize = 1900;
const CARD_MAX: usize = 3900;

struct Inner {
    interaction: Arc<ServerInteraction>,
    link: Arc<AgentLink>,
    store: Store,
    settings: SamplingSettings,
    limiter: SamplingLimiter,
    log: Logger,
    data_dir: std::path::PathBuf,
    config: Arc<Config>,
}

/// L'hôte : fabrique le gestionnaire d'un appel d'outil.
pub struct ServerMcpHost {
    inner: Arc<Inner>,
}

impl ServerMcpHost {
    pub fn new(
        interaction: Arc<ServerInteraction>,
        link: Arc<AgentLink>,
        store: Store,
        config: Arc<Config>,
        log: Logger,
    ) -> Arc<ServerMcpHost> {
        let m = &config.mcp;
        Arc::new(ServerMcpHost {
            inner: Arc::new(Inner {
                interaction,
                link,
                store,
                settings: SamplingSettings {
                    max_tokens: m.sampling_max_tokens,
                    per_call: m.sampling_max_per_call,
                    per_hour: m.sampling_max_per_hour,
                },
                limiter: SamplingLimiter::new(),
                log,
                data_dir: config.data_dir.clone(),
                config,
            }),
        })
    }
}

impl McpHost for ServerMcpHost {
    fn requests(&self, server: &str, session_id: &str, call_id: &str) -> Arc<dyn ServerRequests> {
        Arc::new(Requests {
            inner: self.inner.clone(),
            server: server.to_string(),
            session: session_id.to_string(),
            call: call_id.to_string(),
        })
    }
}

struct Requests {
    inner: Arc<Inner>,
    server: String,
    session: String,
    call: String,
}

impl Drop for Requests {
    fn drop(&mut self) {
        self.inner.limiter.forget_call(&self.call);
    }
}

fn decline() -> Value {
    json!({"action": "decline"})
}

fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut o: String = s.chars().take(max.saturating_sub(1)).collect();
    o.push('…');
    o
}

#[async_trait]
impl ServerRequests for Requests {
    async fn elicit(&self, params: Value, cancel: CancellationToken) -> Value {
        let i = &self.inner;
        let form = match parse_elicitation(&params) {
            Ok(f) => f,
            Err(_) => {
                i.log.warn(&format!(
                    "mcp: elicitation from '{}' refused (unsupported request)",
                    self.server
                ));
                return decline();
            }
        };
        // Sans humain : décliné d'office, jamais de réponse automatique.
        if i.interaction.is_unattended(&self.session) {
            i.log.info(&format!(
                "mcp: elicitation from '{}' declined (no human in this run)",
                self.server
            ));
            return decline();
        }
        let all = form.questions(&self.server);
        let mut only: Vec<usize> = (0..all.len()).collect();
        let mut raw: Vec<String> = vec![String::new(); all.len()];
        for attempt in 0..ELICIT_ATTEMPTS {
            let qs: Vec<Question> = only
                .iter()
                .map(|&k| {
                    let (qid, text, choices) = &all[k];
                    let prefix = if attempt > 0 {
                        "Invalid answer, try again. "
                    } else {
                        ""
                    };
                    Question {
                        qid: qid.clone(),
                        question: cut(&format!("{prefix}{text}"), QUESTION_MAX),
                        choices: choices.clone(),
                        multi_select: false,
                    }
                })
                .collect();
            let answers = match i.interaction.clarify(&self.session, qs, &cancel).await {
                Ok(a) => a,
                Err(e) => {
                    // Aucun humain pour répondre : décliné ; délai ou interruption : annulé.
                    let nobody = e.contains("cannot answer") || e.contains("nobody");
                    i.log.info(&format!(
                        "mcp: elicitation from '{}' {}",
                        self.server,
                        if nobody {
                            "declined (nobody to answer)"
                        } else {
                            "not answered"
                        }
                    ));
                    return if nobody {
                        decline()
                    } else {
                        json!({"action": "cancel"})
                    };
                }
            };
            for (n, &k) in only.iter().enumerate() {
                raw[k] = answers.get(n).cloned().unwrap_or_default();
            }
            match form.answers(&raw) {
                Ok(Some(content)) => {
                    return json!({"action": "accept", "content": content});
                }
                Ok(None) => return decline(),
                Err(bad) => {
                    only = (0..all.len())
                        .filter(|k| bad.contains(&all[*k].0))
                        .collect();
                    for &k in &only {
                        raw[k].clear();
                    }
                }
            }
        }
        decline()
    }

    async fn sample(
        &self,
        params: Value,
        cancel: CancellationToken,
    ) -> Result<Value, (i64, String)> {
        let i = &self.inner;
        let reject = |why: &str| Err((-1, why.to_string()));
        let req = match parse_sampling(&params, &i.settings) {
            Ok(r) => r,
            Err(why) => return Err((-32602, why.to_string())),
        };
        if i.interaction.is_unattended(&self.session) {
            return reject("sampling is not available without a human (background run)");
        }
        if i.limiter
            .try_acquire(&self.server, &self.call, &i.settings, Instant::now())
            .is_err()
        {
            i.log.warn(&format!(
                "mcp: sampling from '{}' over its limit",
                self.server
            ));
            return reject("sampling request limit reached");
        }
        let Some(layer) = i.link.layer() else {
            return reject("sampling is not available");
        };
        let Ok(rec) = i.store.get_session(&SessionId(self.session.clone())).await else {
            return reject("unknown session");
        };
        let profile = rec.profile.as_str();
        let allowed = session_allowed(&i.store, &i.config, &layer.profiles, &rec.id, profile).await;
        let q = ModelQuery {
            usage: "mcp",
            profile,
            allowed: allowed.as_deref(),
            ..Default::default()
        };
        let _ = &i.data_dir;
        let Ok(choice) = resolve_model_for(&i.store, &i.config, &layer.profiles, &q).await else {
            return reject("no model is allowed for this request");
        };
        // La carte : les messages, le modèle et les bornes ; ni « session » ni « toujours ».
        let nonce = {
            let mut b = [0u8; 8];
            let _ = getrandom::fill(&mut b);
            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
        };
        let spec = ApprovalSpec {
            command: cut(&req.card_text(&self.server, &choice.model), CARD_MAX),
            description: format!("MCP {} asks the model for a reply", self.server),
            pattern_key: format!("mcp_sampling:{}:{nonce}", self.server),
            allow_session: false,
            allow_permanent: false,
            tainted_by: Vec::new(),
        };
        match i.interaction.approve(&self.session, &spec, &cancel).await {
            ApprovalDecision::Once | ApprovalDecision::Session | ApprovalDecision::Always => {}
            _ => return reject("sampling request rejected by the user"),
        }
        let mut msgs = Vec::new();
        let msg = |role: &str, content: String| ChatMessage {
            role: role.into(),
            content,
            tool_calls: None,
            tool_call_id: None,
        };
        if let Some(s) = &req.system {
            msgs.push(msg("system", s.clone()));
        }
        for (role, text) in &req.messages {
            msgs.push(msg(role, text.clone()));
        }
        // Aucun outil n'est exposé : `complete_text_limited` est une complétion de texte seule.
        let done = tokio::select! {
            r = layer.agent.complete_text_limited(&choice.model, msgs, allowed.clone()) => r,
            _ = cancel.cancelled() => return reject("interrupted"),
        };
        let Ok(text) = done else {
            return Err((-32603, "the model did not answer".into()));
        };
        // Le plafond de jetons : le client de chat n'a pas de paramètre `max_tokens` ; la réponse
        // est coupée à ~4 caractères par jeton.
        let limit = (req.max_tokens as usize).saturating_mul(4);
        let cut_short = text.chars().count() > limit;
        let text: String = text.chars().take(limit).collect();
        Ok(json!({
            "role": "assistant",
            "content": {"type": "text", "text": text},
            "model": choice.model,
            "stopReason": if cut_short { "maxTokens" } else { "endTurn" },
        }))
    }
}
