//! `text_to_speech` : lit un texte à voix haute par le modèle de synthèse que `config.yaml` déclare
//! (`routing.speech`, provider `openai-compatible` avec clé : `POST <base_url>/audio/speech`) et
//! écrit l'enregistrement dans l'espace de travail de la session (`audio/<nom>.mp3`).
//!
//! Même régime qu'`image_generate` (c'est un coût) :
//! - **carte d'approbation à chaque appel**, qui montre le modèle et le début du texte ; « session »
//!   existe, « toujours » non ; refusé aux sous-agents et aux scripts `execute_code` ;
//! - le provider vient de `routing.speech` seul (jamais `routing.default`) et doit être permis au
//!   profil ; sans clé, l'outil n'est pas proposé ;
//! - bornes : [`MAX_CHARS`] caractères par appel, [`MAX_PER_SESSION`] appels par session et
//!   [`PER_HOUR`] par heure, par personne et pour le serveur (comptés à l'envoi : une requête partie est
//!   facturable) ;
//! - écriture par l'ordre `write_bytes` du démon (quota, atomicité) ; l'outil rend le chemin
//!   virtuel, jamais l'audio ni la réponse du provider. Rien du texte n'est journalisé.

use crate::limits::{Limit, Near, Rate};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use neo_store::config::Config;
use neo_store::Store;
use neo_tools::bytes_client::{write_all, BytesError};
use neo_tools::client::ToolClient;
use neo_tools::image_api::Billed;
use neo_tools::proxy::{display, RootsView};
use neo_tools::tts_api::{mime_of, synthesize, SpeechRequest};
use serde_json::{json, Value};

use super::image_generate::{available_alias, target_of};
use super::model_usage::{explicit_model, record_media};
use super::AgentLink;

pub const TOOL_NAME: &str = "text_to_speech";

/// Characters of text one call speaks.
pub const MAX_CHARS: usize = 4_000;
/// Calls per session and per hour (whole server).
pub const MAX_PER_SESSION: u32 = 10;
pub const PER_HOUR: Limit = Limit {
    what: "speech calls an hour",
    per_person: 60,
    server: 1200,
};
const SESSIONS_TRACKED: usize = 2_048;
const PREVIEW_CHARS: usize = 200;
const TIMEOUT: Duration = Duration::from_secs(60);
const VOICE: &str = "alloy";
const FORMAT: &str = "mp3";

#[derive(Default)]
struct Counts {
    per_session: HashMap<String, u32>,
    order: VecDeque<String>,
}

pub struct TextToSpeechTool {
    client: Arc<ToolClient>,
    store: Store,
    link: Arc<AgentLink>,
    config: Arc<Config>,
    home: PathBuf,
    roots: Arc<dyn RootsView>,
    counts: Mutex<Counts>,
    hourly: Rate,
}

/// Vrai quand `routing.speech` peut servir.
pub fn available(config: &Config, home: &std::path::Path) -> bool {
    crate::voices::provider(config, home).is_some()
        || config
            .routing
            .speech
            .as_deref()
            .is_some_and(|a| available_alias(config, home, a))
}

impl TextToSpeechTool {
    pub fn new(
        client: Arc<ToolClient>,
        store: Store,
        link: Arc<AgentLink>,
        config: Arc<Config>,
        home: PathBuf,
        roots: Arc<dyn RootsView>,
    ) -> TextToSpeechTool {
        TextToSpeechTool {
            client,
            store,
            link,
            config,
            home,
            roots,
            counts: Mutex::new(Counts::default()),
            hourly: Rate::hourly(PER_HOUR),
        }
    }

    /// [`Self::reserve`] for whoever asked for the turn of `session`, warning the administrators when due.
    async fn take(&self, session: &str) -> Result<u32, String> {
        let layer = self.link.layer();
        let who = match &layer {
            Some(l) => l.acting_login(session).await,
            None => None,
        };
        let (left, near) = self.reserve(session, who.as_deref().unwrap_or(""))?;
        if let Some(l) = layer {
            l.warn_limit(near);
        }
        Ok(left)
    }

    /// One call of `session`, which `who` asked for (`""`: nobody): what is left for the conversation.
    fn reserve(&self, session: &str, who: &str) -> Result<(u32, Option<Near>), String> {
        let mut c = self.counts.lock().unwrap_or_else(|p| p.into_inner());
        let used = c.per_session.get(session).copied().unwrap_or(0);
        if used >= MAX_PER_SESSION {
            return Err(format!(
                "speech limit reached for this session ({MAX_PER_SESSION} calls)"
            ));
        }
        let near = self
            .hourly
            .take(who)
            .map_err(|f| f.message("try again later"))?;
        if !c.per_session.contains_key(session) {
            c.order.push_back(session.to_owned());
            while c.order.len() > SESSIONS_TRACKED {
                if let Some(old) = c.order.pop_front() {
                    c.per_session.remove(&old);
                }
            }
        }
        c.per_session.insert(session.to_owned(), used + 1);
        Ok((MAX_PER_SESSION - used - 1, near))
    }
}

impl TextToSpeechTool {
    /// The text spoken with one of the voices of the session's owner.
    async fn cloned(
        &self,
        ctx: &ToolCtx,
        wanted: &str,
        text: &str,
    ) -> Result<(Vec<u8>, u32, String), String> {
        let sid = neo_store::SessionId(ctx.session_id.clone());
        // A cloned voice goes to its own provider, outside the declared models: the data levels apply to it too.
        let profile = self
            .store
            .get_session(&sid)
            .await
            .map_err(|_| "this session cannot be read".to_owned())?
            .profile;
        let profiles = neo_store::profiles::ProfileRegistry::new(self.config.data_dir.clone());
        if let Some(provider) = crate::voices::provider(&self.config, &self.home) {
            if !neo_store::data_levels::provider_may(&self.config, &profiles, &profile, &provider) {
                return Err(format!(
                    "the data of this conversation may not be sent to the provider `{provider}` \
                     (data levels): no cloned voice here"
                ));
            }
        }
        let owner = self
            .store
            .session_owner(&sid)
            .await
            .ok()
            .flatten()
            .ok_or_else(|| "this session has no owner: no voice can be used".to_owned())?;
        let (voice, sample) = crate::voices::find(&self.home, &owner, wanted)?;
        let left = self.take(&ctx.session_id).await?;
        let audio = tokio::select! {
            biased;
            _ = ctx.cancel.cancelled() => return Err("the speech synthesis was interrupted".to_owned()),
            r = crate::voices::speak(&self.config, &self.home, &voice, &sample, text, TIMEOUT) => r?,
        };
        Ok((audio, left, voice.model))
    }
}

/// Plain file stem: letters, digits, `-` and `_`, at most 60 characters.
fn clean_stem(raw: &str) -> String {
    let stem = raw.trim().rsplit(['/', '\\']).next().unwrap_or("");
    let stem = stem.rsplit_once('.').map_or(stem, |(s, _)| s);
    let mut out = String::new();
    for c in stem.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.chars().count() >= 60 {
            break;
        }
    }
    out.trim_matches(['-', '_']).to_owned()
}

#[async_trait::async_trait]
impl Tool for TextToSpeechTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": TOOL_NAME,
            "description": format!(
                "Speak a text aloud with the server's text-to-speech model and save the recording in \
                 the session workspace (audio/<name>.mp3); returns its path. It costs money: the user \
                 is asked to approve each call, at most {MAX_PER_SESSION} calls per session, \
                 {MAX_CHARS} characters each."
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "text": {"type": "string", "description": "The text to speak."},
                    "voice": {"type": "string",
                        "description": "Only when the user asks for a recorded voice: \"mine\" for their own, or a voice name."},
                    "filename": {"type": "string",
                        "description": "Optional file name without extension (letters, digits, - and _)."}
                },
                "required": ["text"],
                "additionalProperties": false
            }
        })
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        let text = args.get("text").and_then(Value::as_str).unwrap_or("");
        let alias = self.config.routing.speech.as_deref().unwrap_or("?");
        let mut shown: String = text.chars().take(PREVIEW_CHARS).collect();
        if text.chars().count() > PREVIEW_CHARS {
            shown.push('…');
        }
        let voice = args.get("voice").and_then(Value::as_str).map(str::trim);
        let alias = match voice.filter(|v| !v.is_empty()) {
            Some(v) => format!("voice {v}"),
            None => alias.to_owned(),
        };
        let alias = alias.as_str();
        Some(ApprovalSpec {
            command: format!(
                "text_to_speech {} ({} characters, paid)",
                display(alias),
                text.chars().count()
            ),
            description: format!(
                "Speak a text with the paid model {} and save the recording in the session \
                 workspace. The text starts with: {}",
                display(alias),
                display(&shown)
            ),
            pattern_key: format!("text_to_speech:{alias}"),
            allow_session: true,
            allow_permanent: false,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let text: String = args
            .get("text")
            .and_then(Value::as_str)
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty() && t.chars().count() <= MAX_CHARS)
            .ok_or_else(|| {
                format!("invalid arguments: `text` must be a non-empty string of at most {MAX_CHARS} characters")
            })?;
        let stem = match args.get("filename") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => clean_stem(s),
            Some(_) => return Err("invalid arguments: `filename` must be a string".to_owned()),
        };
        let wanted = args
            .get("voice")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let (audio, left, alias) = match wanted {
            Some(wanted) => self.cloned(&ctx, wanted, &text).await?,
            None => {
                let chosen = explicit_model(
                    &self.store,
                    &self.config,
                    &self.link,
                    &ctx.session_id,
                    "speech",
                )
                .await
                .ok_or_else(|| {
                    "no model is set for the usage `speech` (routing.speech)".to_owned()
                })?;
                let target = target_of(&self.config, &self.home, Some(&chosen.alias))
                    .await
                    .ok_or_else(|| {
                        "the speech provider is not usable: it must be openai-compatible, with an API key \
                     (api_key_env) that is set, or OAuth"
                            .to_owned()
                    })?;
                let left = self.take(&ctx.session_id).await?;
                let req = SpeechRequest {
                    base_url: &target.base_url,
                    key: &target.key,
                    headers: &target.headers,
                    query: &target.query,
                    model_id: &target.model_id,
                    voice: VOICE,
                    reference: None,
                    text: &text,
                    format: FORMAT,
                    timeout: TIMEOUT,
                };

                let audio = tokio::select! {
                    biased;
                    _ = ctx.cancel.cancelled() => return Err("the speech synthesis was interrupted".to_owned()),
                    r = tokio::time::timeout(TIMEOUT, synthesize(&req)) => match r {
                        Ok(r) => r?,
                        Err(_) => return Err(format!("the speech provider did not answer within {} s", TIMEOUT.as_secs())),
                    },
                };
                (audio, left, target.alias)
            }
        };
        // Speech answers are bare audio: no billed amount. Such models are priced per input
        // character, so the declared input price ($ per million) gives the cost.
        let price = self
            .config
            .effective_models()
            .get(&alias)
            .and_then(|m| m.price_input)
            .unwrap_or(0.0);
        let billed = Billed {
            cost_nusd: (text.chars().count() as f64 * price * 1_000.0).round() as u64,
            ..Billed::default()
        };
        record_media(&self.store, &ctx.session_id, &alias, billed).await;
        let stem = if stem.is_empty() {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("speech-{secs}-{}", MAX_PER_SESSION - left)
        } else {
            stem
        };
        let rel = format!("audio/{stem}.mp3");
        let path = format!("@workspace/{rel}");
        write_all(
            &self.client,
            &ctx.session_id,
            &path,
            self.roots.grants_for(&ctx.session_id),
            &audio,
            &ctx.cancel,
        )
        .await
        .map_err(|e| match e {
            BytesError::TooLarge => "the recording is too large to save".to_owned(),
            BytesError::Failed(m) | BytesError::Unavailable(m) => {
                format!("the recording could not be saved ({m})")
            }
        })?;
        Ok(ToolOutput {
            content: json!({
                "ok": true,
                "path": path,
                "app_path": format!("/workspace/{}/{rel}", ctx.session_id),
                "mime": mime_of(FORMAT),
                "bytes": audio.len(),
                "model": alias,
                "calls_left_this_session": left,
            })
            .to_string(),
            truncated: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::clean_stem;

    #[test]
    fn stems_are_plain() {
        assert_eq!(clean_stem("Hello World!.mp3"), "Hello-World");
        assert_eq!(clean_stem("../../etc/x"), "x");
        assert_eq!(clean_stem("..."), "");
    }
}
