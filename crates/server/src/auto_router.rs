//! Routage automatique (`routing.auto`) : un modèle « routeur » (Jev de TypeSafe, via OpenRouter)
//! classe le message d'un tour en `simple`, `intermediate` ou `complex`, et le tour tourne sur le
//! modèle déclaré pour ce palier.
//!
//! Jev ne parle pas le format chat : il se joint par l'API Decisions (`POST <base_url>/decisions`),
//! avec une question `choice` dont les clés de `criteria` sont les paliers ; la réponse porte le
//! gagnant et les probabilités. Rien n'est jamais fatal : une erreur, un délai, une réponse
//! illisible ou un doute (`min_confidence`) donnent le palier de repli (`fallback_tier`), et le
//! tour a lieu.
//!
//! Seule une session dont le modèle EST l'alias du routage passe ici (`Agent::with_turn_router`) :
//! un agent qui nomme un autre modèle n'appelle jamais le routeur. Le message part chez le
//! fournisseur du routeur : il est tronqué à [`MAX_PROMPT_CHARS`].

use std::sync::Arc;
use std::time::Duration;

use neo_core::{Routed, TurnRouter};
use neo_store::config::{AutoRouting, Config, AUTO_ROUTER_EFFORTS, AUTO_TIERS};
use neo_store::{SessionId, Store};
use serde_json::{json, Value};

use crate::log::Logger;

/// Caractères du message envoyés au routeur (début du message : c'est lui qui dit la tâche).
pub const MAX_PROMPT_CHARS: usize = 6000;
/// Taille maximale d'une réponse du routeur lue.
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const DEFAULT_INSTRUCTIONS: &str =
    "Classify how demanding the user's request is for an AI assistant \
that can use tools (files, shell, web). Pick the lowest tier that will do the job well.";
const SIMPLE: &str = "A short, self-contained request: a greeting, a quick factual question, a \
rewording, a translation, a trivial lookup or a one-step command. No multi-step reasoning.";
const INTERMEDIATE: &str = "An ordinary task: explaining a concept, summarizing or drafting a \
document, a small edit or script, answering with some reasoning or a few tool calls.";
const COMPLEX: &str =
    "A demanding task: debugging or designing across several files, architecture \
or algorithmic work, careful multi-step planning, long research, math or logic that needs deep \
reasoning, or anything where a mistake is costly.";

const EFFORT_INSTRUCTIONS: &str =
    "Decide how much step-by-step reasoning the assistant should spend \
before answering this request. Pick the lowest level that will do the job well.";
const EFFORT_LOW: &str =
    "Little or no deliberation needed: a direct answer, a lookup, a rewording or a \
mechanical edit, even if it is long.";
const EFFORT_MEDIUM: &str =
    "Some reasoning needed: weighing a few options, a short derivation, planning \
a handful of steps.";
const EFFORT_HIGH: &str =
    "Deep reasoning needed: subtle bugs, concurrency, algorithms, math or logic \
puzzles, trade-offs with many interacting constraints, or anything where a wrong turn is costly.";

/// Le corps de la requête Decisions pour `prompt`. Avec `effort: router`, une seconde question
/// (`effort`) part dans la même requête : les questions sont traitées en parallèle.
pub fn request_body(auto: &AutoRouting, router_model: &str, prompt: &str) -> Value {
    let clipped: String = prompt.chars().take(MAX_PROMPT_CHARS).collect();
    let pick = |own: &str, builtin: &'static str| -> String {
        if own.trim().is_empty() {
            builtin.to_owned()
        } else {
            own.trim().to_owned()
        }
    };
    let mut questions = json!({
        "tier": {
            "type": "choice",
            "instructions": pick(&auto.instructions, DEFAULT_INSTRUCTIONS),
            "criteria": {
                "simple": pick(&auto.simple_hint, SIMPLE),
                "intermediate": pick(&auto.intermediate_hint, INTERMEDIATE),
                "complex": pick(&auto.complex_hint, COMPLEX),
            },
        }
    });
    if auto.effort == "router" {
        questions["effort"] = json!({
            "type": "choice",
            "instructions": pick(&auto.effort_instructions, EFFORT_INSTRUCTIONS),
            "criteria": {
                "low": pick(&auto.effort_low_hint, EFFORT_LOW),
                "medium": pick(&auto.effort_medium_hint, EFFORT_MEDIUM),
                "high": pick(&auto.effort_high_hint, EFFORT_HIGH),
            },
        });
    }
    json!({
        "model": router_model,
        "state": { "request": clipped },
        "questions": questions,
    })
}

/// Le gagnant de la question `key` d'une réponse Decisions, parmi `allowed`. `None` : réponse
/// inutilisable, ou doute (la probabilité du gagnant est sous `min_confidence`).
fn choice_of(
    answer: &Value,
    key: &str,
    allowed: &[&'static str],
    min_confidence: f64,
) -> Option<&'static str> {
    let a = answer.get("answers")?.get(key)?;
    let choice = a.get("choice")?.as_str()?;
    let won = allowed.iter().copied().find(|t| *t == choice)?;
    if min_confidence > 0.0 {
        // Sans probabilités, on ne peut pas juger du doute : le gagnant est gardé.
        if let Some(p) = a
            .get("probabilities")
            .and_then(|p| p.get(won))
            .and_then(Value::as_f64)
        {
            if p < min_confidence {
                return None;
            }
        }
    }
    Some(won)
}

/// Le palier d'une réponse Decisions (voir [`choice_of`]).
pub fn tier_of(answer: &Value, min_confidence: f64) -> Option<&'static str> {
    choice_of(answer, "tier", &AUTO_TIERS, min_confidence)
}

/// L'effort (`low`, `medium`, `high`) d'une réponse Decisions (voir [`choice_of`]).
pub fn effort_of(answer: &Value, min_confidence: f64) -> Option<&'static str> {
    choice_of(answer, "effort", &AUTO_ROUTER_EFFORTS, min_confidence)
}

/// L'effort du tour routé : `off` ne le touche pas ; `tier` suit le palier ; `router` suit le routeur,
/// et le palier quand le routeur n'a rien dit de sûr. Toujours sous `max_effort`.
pub fn effort_for(auto: &AutoRouting, tier: &str, from_router: Option<&str>) -> Option<String> {
    match auto.effort.as_str() {
        "tier" => auto.effort_of_tier(tier),
        "router" => from_router
            .map(|e| auto.clamp_effort(e))
            .or_else(|| auto.effort_of_tier(tier)),
        _ => None,
    }
}

/// Ce que la réponse du routeur dit avoir consommé et facturé (jetons ; nano-dollars, 0 : non rapporté).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RouterUsage {
    pub input: u64,
    pub output: u64,
    pub cost_nusd: u64,
}

/// Le bloc `usage` d'une réponse Decisions (`input_tokens`, `output_tokens`, `cost` en dollars).
pub fn usage_of(answer: &Value) -> RouterUsage {
    let u = answer.get("usage");
    let n = |k: &str| {
        u.and_then(|u| u.get(k))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    let cost = u
        .and_then(|u| u.get("cost"))
        .and_then(Value::as_f64)
        .filter(|c| c.is_finite() && *c > 0.0)
        .map_or(0, |c| (c * 1e9).round() as u64);
    RouterUsage {
        input: n("input_tokens"),
        output: n("output_tokens"),
        cost_nusd: cost,
    }
}

/// Ce que le routeur a répondu : le palier et l'effort (`None` : pas de réponse sûre) et sa consommation.
struct Verdict {
    tier: Option<&'static str>,
    effort: Option<&'static str>,
    usage: RouterUsage,
}

pub struct AutoRouter {
    store: Store,
    config: Arc<Config>,
    http: reqwest::Client,
    log: Logger,
}

impl AutoRouter {
    pub fn new(store: Store, config: Arc<Config>) -> AutoRouter {
        AutoRouter {
            store,
            config,
            http: reqwest::Client::new(),
            log: Logger::stderr(),
        }
    }

    /// Le palier que le routeur donne à `prompt`, ou la raison de l'échec (sans clé ni message).
    async fn classify(&self, auto: &AutoRouting, prompt: &str) -> Result<Verdict, String> {
        let models = self.config.effective_models();
        let router = models
            .get(&auto.router)
            .ok_or("the router model is not declared")?;
        let providers = self.config.effective_providers();
        let provider = providers
            .get(&router.provider)
            .ok_or("the router provider is not declared")?;
        let home = &self.config.data_dir;
        let key = self
            .config
            .provider_bearer(home, &router.provider)
            .await
            .map_err(|_| "no token for the router provider")?
            .filter(|k| !k.trim().is_empty())
            .ok_or("no API key for the router provider")?;
        let extras = self.config.provider_extras(home, &router.provider);
        let model_id = router.model.as_str();
        let url = format!("{}/decisions", provider.base_url.trim_end_matches('/'));
        let body = serde_json::to_vec(&request_body(auto, model_id, prompt))
            .map_err(|_| "cannot encode the request")?;
        let mut req = self
            .http
            .post(url)
            .timeout(Duration::from_secs(auto.timeout_s))
            .bearer_auth(key)
            .header("content-type", "application/json")
            .body(body);
        if let Some(x) = extras {
            for (k, v) in x.headers {
                req = req.header(k, v);
            }
            if !x.query.is_empty() {
                req = req.query(&x.query);
            }
        }
        let resp = req.send().await.map_err(|e| {
            if e.is_timeout() {
                "the router timed out".to_owned()
            } else {
                "the router is unreachable".to_owned()
            }
        })?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!("the router answered HTTP {}", status.as_u16()));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|_| "the router answer was cut")?;
        if bytes.len() > MAX_RESPONSE_BYTES {
            return Err("the router answer is too large".into());
        }
        let v: Value =
            serde_json::from_slice(&bytes).map_err(|_| "the router answer is not JSON")?;
        Ok(Verdict {
            tier: tier_of(&v, auto.min_confidence),
            effort: effort_of(&v, auto.min_confidence),
            usage: usage_of(&v),
        })
    }
}

#[async_trait::async_trait]
impl TurnRouter for AutoRouter {
    async fn route(&self, session: &str, model: &str, prompt: &str) -> Option<Routed> {
        let auto = self.config.auto_routing_for(model)?;
        let mut from_router = None;
        let (tier, why, kind) = match self.classify(auto, prompt).await {
            Ok(Verdict {
                tier: t,
                effort,
                usage,
            }) => {
                from_router = effort;
                // The router is billed like any model: its call counts in the session's totals and the
                // day's ledgers, under the router's own model (for a sub-agent, `session` is its parent).
                if usage.input + usage.output + usage.cost_nusd > 0 {
                    let _ = self
                        .store
                        .record_router_usage(
                            &SessionId(session.to_owned()),
                            &auto.router,
                            usage.input,
                            usage.output,
                            usage.cost_nusd,
                        )
                        .await;
                }
                match t {
                    Some(t) => (t, None, None),
                    None => (fallback(auto), Some("unsure".to_owned()), Some("unsure")),
                }
            }
            Err(e) => (fallback(auto), Some(e), Some("error")),
        };
        let chosen = auto.model_of(tier).unwrap_or(&auto.intermediate).to_owned();
        let effort = effort_for(auto, tier, from_router);
        self.log.info(&format!(
            "routing.auto: session {session} -> {tier} ({chosen}){}{}",
            effort
                .as_deref()
                .map(|e| format!(", effort {e}"))
                .unwrap_or_default(),
            why.map(|w| format!(" [fallback: {w}]")).unwrap_or_default()
        ));
        Some(Routed {
            model: chosen,
            tier: tier.to_owned(),
            effort,
            fallback: kind.map(str::to_owned),
        })
    }
}

fn fallback(auto: &AutoRouting) -> &'static str {
    AUTO_TIERS
        .iter()
        .copied()
        .find(|t| *t == auto.fallback_tier)
        .unwrap_or("intermediate")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auto() -> AutoRouting {
        AutoRouting {
            router: "jev".into(),
            simple: "fast".into(),
            intermediate: "mid".into(),
            complex: "strong".into(),
            ..AutoRouting::default()
        }
    }

    /// The WebUI form shows the built-in grid as editable text: it must stay the same text.
    #[test]
    fn the_web_form_shows_the_built_in_grid() {
        let form = include_str!("../../../web/src/components/settings/AutoRoutingForm.tsx");
        for t in [
            DEFAULT_INSTRUCTIONS,
            SIMPLE,
            INTERMEDIATE,
            COMPLEX,
            EFFORT_INSTRUCTIONS,
            EFFORT_LOW,
            EFFORT_MEDIUM,
            EFFORT_HIGH,
        ] {
            assert!(form.contains(&format!("{t:?}")), "missing in the form: {t}");
        }
    }

    #[test]
    fn effort_question_uses_the_edited_grid() {
        let mut a = auto();
        a.effort = "router".into();
        a.effort_high_hint = "only rocket science".into();
        let b = request_body(&a, "jev", "x");
        assert_eq!(
            b["questions"]["effort"]["criteria"]["high"],
            "only rocket science"
        );
        assert_eq!(b["questions"]["effort"]["criteria"]["low"], EFFORT_LOW);
    }

    #[test]
    fn request_names_the_three_tiers_and_clips_the_prompt() {
        let long = "é".repeat(MAX_PROMPT_CHARS + 50);
        let b = request_body(&auto(), "typesafe/jev-1.14", &long);
        assert_eq!(b["model"], "typesafe/jev-1.14");
        let crit = b["questions"]["tier"]["criteria"].as_object().unwrap();
        for t in AUTO_TIERS {
            assert!(crit.contains_key(t), "{t}");
        }
        assert_eq!(
            b["state"]["request"].as_str().unwrap().chars().count(),
            MAX_PROMPT_CHARS
        );
    }

    #[test]
    fn custom_hints_replace_the_builtin_ones() {
        let mut a = auto();
        a.complex_hint = "only huge refactors".into();
        let b = request_body(&a, "m", "x");
        assert_eq!(
            b["questions"]["tier"]["criteria"]["complex"],
            "only huge refactors"
        );
        assert_eq!(b["questions"]["tier"]["criteria"]["simple"], SIMPLE);
    }

    #[test]
    fn the_winner_is_read_from_the_answer() {
        let v = json!({"answers": {"tier": {"type": "choice", "choice": "complex",
            "confidence": 0.5, "probabilities": {"simple": 0.1, "intermediate": 0.3, "complex": 0.6}}}});
        assert_eq!(tier_of(&v, 0.0), Some("complex"));
        assert_eq!(tier_of(&v, 0.5), Some("complex"));
        // Under the threshold: the caller falls back.
        assert_eq!(tier_of(&v, 0.7), None);
    }

    #[test]
    fn the_router_usage_is_read_with_the_billed_cost_in_nano_dollars() {
        let v = json!({"usage": {"input_tokens": 420, "output_tokens": 0, "cost": 0.0000176}});
        assert_eq!(
            usage_of(&v),
            RouterUsage {
                input: 420,
                output: 0,
                cost_nusd: 17_600
            }
        );
        assert_eq!(usage_of(&json!({})), RouterUsage::default());
        let bad = json!({"usage": {"input_tokens": "x", "cost": -1.0}});
        assert_eq!(usage_of(&bad), RouterUsage::default());
    }

    #[test]
    fn a_missing_probability_keeps_the_winner_and_garbage_is_refused() {
        let v = json!({"answers": {"tier": {"type": "choice", "choice": "simple"}}});
        assert_eq!(tier_of(&v, 0.9), Some("simple"));
        for bad in [
            json!({}),
            json!({"answers": {"tier": {"type": "refusal"}}}),
            json!({"answers": {"tier": {"choice": "huge"}}}),
        ] {
            assert_eq!(tier_of(&bad, 0.0), None, "{bad}");
        }
    }

    #[test]
    fn the_effort_question_is_sent_only_in_router_mode() {
        let mut a = auto();
        for mode in ["off", "tier"] {
            a.effort = mode.into();
            let b = request_body(&a, "m", "x");
            assert!(b["questions"].get("effort").is_none(), "{mode}");
        }
        a.effort = "router".into();
        let b = request_body(&a, "m", "x");
        let crit = b["questions"]["effort"]["criteria"].as_object().unwrap();
        assert_eq!(crit.len(), 3);
        assert!(b["questions"].get("tier").is_some());
    }

    #[test]
    fn the_effort_is_read_with_the_same_doubt_rule_as_the_tier() {
        let v = json!({"answers": {
            "tier": {"choice": "complex"},
            "effort": {"choice": "high", "probabilities": {"low": 0.1, "medium": 0.3, "high": 0.6}}}});
        assert_eq!(effort_of(&v, 0.5), Some("high"));
        assert_eq!(effort_of(&v, 0.7), None);
        // A level the router may not pick is refused.
        let bad = json!({"answers": {"effort": {"choice": "max"}}});
        assert_eq!(effort_of(&bad, 0.0), None);
        assert_eq!(effort_of(&json!({"answers": {}}), 0.0), None);
    }

    #[test]
    fn the_effort_follows_the_mode_and_never_passes_the_ceiling() {
        let mut a = auto();
        // off: the session's effort stays.
        assert_eq!(effort_for(&a, "complex", Some("high")), None);
        // tier: the tier's effort, whatever the router said.
        a.effort = "tier".into();
        assert_eq!(
            effort_for(&a, "simple", Some("high")).as_deref(),
            Some("low")
        );
        assert_eq!(effort_for(&a, "complex", None).as_deref(), Some("high"));
        // router: its answer, else the tier's.
        a.effort = "router".into();
        assert_eq!(
            effort_for(&a, "simple", Some("medium")).as_deref(),
            Some("medium")
        );
        assert_eq!(effort_for(&a, "complex", None).as_deref(), Some("high"));
        // The ceiling clamps both.
        a.max_effort = "medium".into();
        assert_eq!(
            effort_for(&a, "complex", Some("high")).as_deref(),
            Some("medium")
        );
        assert_eq!(effort_for(&a, "complex", None).as_deref(), Some("medium"));
        assert_eq!(
            effort_for(&a, "simple", Some("low")).as_deref(),
            Some("low")
        );
    }

    /// A real answer of `POST https://openrouter.ai/api/v1/decisions` (typesafe/jev-1.14, 2026-12-16).
    #[test]
    fn a_real_decisions_answer_is_read() {
        let v: Value = serde_json::from_str(
            r#"{"model":"typesafe/jev-1.14-20261014","answers":{"tier":{"type":"choice","choice":"complex","probabilities":{"simple":0,"intermediate":0,"complex":1},"confidence":1}},"usage":{"input_tokens":483,"output_tokens":40,"cost":0.000020286,"is_byok":false,"cost_details":{"upstream_inference_cost":0.000020286}},"id":"gen-dec-1","provider":"TypeSafe"}"#,
        )
        .unwrap();
        assert_eq!(tier_of(&v, 0.5), Some("complex"));
        assert_eq!(
            usage_of(&v),
            RouterUsage {
                input: 483,
                output: 40,
                cost_nusd: 20_286
            }
        );
    }
}
