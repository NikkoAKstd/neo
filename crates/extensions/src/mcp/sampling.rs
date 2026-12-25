//! Sampling MCP (`sampling/createMessage`) : analyse bornée de la demande
//! d'un serveur et limites de fréquence.
//!
//! Le serveur demande une complétion au modèle de l'utilisateur. Le serveur hôte ne répond
//! qu'après approbation humaine de CHAQUE demande (jamais « toujours »), avec le modèle de
//! l'usage de routage `mcp`, sans aucun outil, et la réponse ne revient qu'au serveur
//! demandeur. Ici : ce qui n'a pas besoin du serveur hôte (analyse, bornes, limiteur).

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::elicit::clean;

/// Messages d'une demande, au plus.
pub const MAX_MESSAGES: usize = 16;
/// Texte total des messages, au plus (caractères).
pub const MAX_TOTAL_CHARS: usize = 32 * 1024;
/// Prompt système, au plus (caractères).
pub const MAX_SYSTEM_CHARS: usize = 8 * 1024;

/// Réglages (`mcp.sampling_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SamplingSettings {
    /// Plafond de `maxTokens` de la réponse.
    pub max_tokens: u32,
    /// Demandes acceptées par appel d'outil, au plus.
    pub per_call: u32,
    /// Demandes acceptées par serveur et par heure, au plus.
    pub per_hour: u32,
}

impl Default for SamplingSettings {
    fn default() -> Self {
        SamplingSettings {
            max_tokens: 1024,
            per_call: 3,
            per_hour: 20,
        }
    }
}

/// Une demande analysée.
#[derive(Debug, Clone, PartialEq)]
pub struct SamplingRequest {
    /// `(rôle, texte)` ; rôles `user` ou `assistant`.
    pub messages: Vec<(String, String)>,
    pub system: Option<String>,
    /// `maxTokens` demandé, avant plafonnement.
    pub requested_max_tokens: u64,
    /// Après plafonnement par [`SamplingSettings::max_tokens`].
    pub max_tokens: u32,
    pub temperature: Option<f64>,
}

impl SamplingRequest {
    /// Ce que montre la carte d'approbation (texte nettoyé, borné).
    pub fn card_text(&self, server: &str, model: &str) -> String {
        let mut out = format!(
            "MCP server '{server}' asks the model '{model}' to write a reply \
             (up to {} tokens",
            self.max_tokens
        );
        if self.requested_max_tokens > u64::from(self.max_tokens) {
            out.push_str(&format!(", {} requested", self.requested_max_tokens));
        }
        out.push_str(").\n");
        if let Some(s) = &self.system {
            out.push_str(&format!("system: {}\n", clip_chars(s, 600)));
        }
        for (role, text) in &self.messages {
            out.push_str(&format!("{role}: {}\n", clip_chars(text, 800)));
        }
        out
    }
}

fn clip_chars(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut o: String = s.chars().take(n.saturating_sub(1)).collect();
        o.push('…');
        o
    }
}

/// Texte d'un contenu de message : un bloc `{type:"text", text}` ou un tableau de tels
/// blocs. Image, audio, ressource : refusés.
fn content_text(c: &Value) -> Result<String, &'static str> {
    match c {
        Value::Object(_) => block_text(c),
        Value::Array(a) if !a.is_empty() && a.len() <= 8 => {
            let mut out = String::new();
            for b in a {
                out.push_str(&block_text(b)?);
            }
            Ok(out)
        }
        _ => Err("unsupported message content"),
    }
}

fn block_text(b: &Value) -> Result<String, &'static str> {
    if b.get("type").and_then(Value::as_str) != Some("text") {
        return Err("only text content is supported");
    }
    b.get("text")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or("text content without text")
}

/// Analyse `params` d'un `sampling/createMessage`. Le texte est nettoyé des caractères de
/// contrôle et invisibles (les sauts de ligne sont gardés).
pub fn parse_sampling(
    params: &Value,
    settings: &SamplingSettings,
) -> Result<SamplingRequest, &'static str> {
    if params.get("tools").is_some() || params.get("toolChoice").is_some() {
        // Le modèle ne reçoit jamais d'outil pendant une complétion demandée par un serveur.
        return Err("tools are not supported in sampling requests");
    }
    let list = params
        .get("messages")
        .and_then(Value::as_array)
        .ok_or("no messages")?;
    if list.is_empty() || list.len() > MAX_MESSAGES {
        return Err("too many or no messages");
    }
    let mut messages = Vec::new();
    let mut total = 0usize;
    for m in list {
        let role = match m.get("role").and_then(Value::as_str) {
            Some(r @ ("user" | "assistant")) => r,
            _ => return Err("invalid message role"),
        };
        let text = content_text(m.get("content").ok_or("message without content")?)?;
        let text = keep_lines(&text);
        total += text.chars().count();
        if total > MAX_TOTAL_CHARS {
            return Err("messages too long");
        }
        messages.push((role.to_string(), text));
    }
    let system = match params.get("systemPrompt") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if s.chars().count() > MAX_SYSTEM_CHARS {
                return Err("system prompt too long");
            }
            Some(keep_lines(s))
        }
        Some(_) => return Err("invalid system prompt"),
    };
    let requested = params
        .get("maxTokens")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .ok_or("maxTokens is required")?;
    let max_tokens =
        u32::try_from(requested.min(u64::from(settings.max_tokens))).unwrap_or(settings.max_tokens);
    let temperature = params
        .get("temperature")
        .and_then(Value::as_f64)
        .filter(|t| (0.0..=2.0).contains(t));
    Ok(SamplingRequest {
        messages,
        system,
        requested_max_tokens: requested,
        max_tokens,
        temperature,
    })
}

/// Comme [`clean`] mais en gardant les sauts de ligne (un prompt est multiligne).
fn keep_lines(s: &str) -> String {
    s.split('\n')
        .map(|l| clean(l, usize::MAX / 2))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Pourquoi une demande est refusée par les limites.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SamplingDenied {
    PerCall,
    PerHour,
}

/// Limiteur de demandes : par appel d'outil (`call_id`) et par serveur et par heure.
#[derive(Default)]
pub struct SamplingLimiter {
    inner: Mutex<LimiterState>,
}

#[derive(Default)]
struct LimiterState {
    per_call: HashMap<String, u32>,
    hourly: HashMap<String, VecDeque<Instant>>,
}

const WINDOW: Duration = Duration::from_secs(3600);
/// Appels suivis, au plus (au-delà, le plus ancien est oublié : l'état reste borné).
const MAX_TRACKED_CALLS: usize = 256;

impl SamplingLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Compte une demande si les limites le permettent. À appeler AVANT la carte : une
    /// demande refusée par l'humain compte aussi (un serveur ne harcèle pas de cartes).
    pub fn try_acquire(
        &self,
        server: &str,
        call_id: &str,
        s: &SamplingSettings,
        now: Instant,
    ) -> Result<(), SamplingDenied> {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let calls = st.per_call.get(call_id).copied().unwrap_or(0);
        if calls >= s.per_call {
            return Err(SamplingDenied::PerCall);
        }
        let q = st.hourly.entry(server.to_string()).or_default();
        while q.front().is_some_and(|t| now.duration_since(*t) >= WINDOW) {
            q.pop_front();
        }
        if q.len() >= s.per_hour as usize {
            return Err(SamplingDenied::PerHour);
        }
        q.push_back(now);
        if st.per_call.len() >= MAX_TRACKED_CALLS && !st.per_call.contains_key(call_id) {
            st.per_call.clear();
        }
        *st.per_call.entry(call_id.to_string()).or_insert(0) += 1;
        Ok(())
    }

    /// L'appel d'outil est fini : son compteur est oublié.
    pub fn forget_call(&self, call_id: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .per_call
            .remove(call_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn st() -> SamplingSettings {
        SamplingSettings::default()
    }

    fn req(extra: Value) -> Value {
        let mut v = json!({"messages": [{"role": "user", "content": {"type": "text", "text": "hi"}}],
                           "maxTokens": 50});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    }

    #[test]
    fn a_plain_request_parses() {
        let r = parse_sampling(
            &req(json!({"systemPrompt": "be brief", "temperature": 0.5})),
            &st(),
        )
        .unwrap();
        assert_eq!(r.messages, [("user".to_string(), "hi".to_string())]);
        assert_eq!(r.system.as_deref(), Some("be brief"));
        assert_eq!((r.requested_max_tokens, r.max_tokens), (50, 50));
        assert_eq!(r.temperature, Some(0.5));
    }

    #[test]
    fn max_tokens_is_capped_and_required() {
        let r = parse_sampling(&req(json!({"maxTokens": 100000})), &st()).unwrap();
        assert_eq!((r.requested_max_tokens, r.max_tokens), (100000, 1024));
        assert!(r.card_text("srv", "m").contains("100000 requested"));
        assert!(parse_sampling(&req(json!({"maxTokens": 0})), &st()).is_err());
        let mut no = req(json!({}));
        no.as_object_mut().unwrap().remove("maxTokens");
        assert!(parse_sampling(&no, &st()).is_err());
    }

    #[test]
    fn tools_images_roles_and_sizes_are_refused() {
        assert!(parse_sampling(&req(json!({"tools": []})), &st()).is_err());
        assert!(parse_sampling(&req(json!({"toolChoice": {"mode": "auto"}})), &st()).is_err());
        let img = json!({"messages": [{"role": "user", "content": {"type": "image", "data": "x", "mimeType": "image/png"}}], "maxTokens": 5});
        assert!(parse_sampling(&img, &st()).is_err());
        let sys = json!({"messages": [{"role": "system", "content": {"type": "text", "text": "x"}}], "maxTokens": 5});
        assert!(parse_sampling(&sys, &st()).is_err());
        let many: Vec<Value> = (0..17)
            .map(|_| json!({"role": "user", "content": {"type": "text", "text": "x"}}))
            .collect();
        assert!(parse_sampling(&json!({"messages": many, "maxTokens": 5}), &st()).is_err());
        let big = "x".repeat(MAX_TOTAL_CHARS + 1);
        let r = json!({"messages": [{"role": "user", "content": {"type": "text", "text": big}}], "maxTokens": 5});
        assert!(parse_sampling(&r, &st()).is_err());
        assert!(parse_sampling(&json!({"maxTokens": 5}), &st()).is_err());
    }

    #[test]
    fn text_blocks_array_and_hidden_characters() {
        let r = json!({"messages": [{"role": "user", "content": [
            {"type": "text", "text": "a\u{202e}b"}, {"type": "text", "text": "c"}]}], "maxTokens": 5});
        let p = parse_sampling(&r, &st()).unwrap();
        assert_eq!(p.messages[0].1, "a bc");
    }

    #[test]
    fn the_limiter_holds_per_call_and_per_hour() {
        let l = SamplingLimiter::new();
        let s = SamplingSettings {
            per_call: 2,
            per_hour: 3,
            ..st()
        };
        let t0 = Instant::now();
        assert!(l.try_acquire("a", "c1", &s, t0).is_ok());
        assert!(l.try_acquire("a", "c1", &s, t0).is_ok());
        assert_eq!(
            l.try_acquire("a", "c1", &s, t0),
            Err(SamplingDenied::PerCall)
        );
        assert!(l.try_acquire("a", "c2", &s, t0).is_ok());
        // Quatrième dans l'heure pour `a`.
        assert_eq!(
            l.try_acquire("a", "c3", &s, t0),
            Err(SamplingDenied::PerHour)
        );
        // Un autre serveur a son propre compte.
        assert!(l.try_acquire("b", "c4", &s, t0).is_ok());
        // Une heure plus tard, la fenêtre est libre.
        let later = t0 + WINDOW;
        assert!(l.try_acquire("a", "c5", &s, later).is_ok());
        l.forget_call("c1");
        assert!(l.try_acquire("a", "c1", &s, later).is_ok());
    }
}
