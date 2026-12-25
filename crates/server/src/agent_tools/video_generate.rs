//! `video_generate` : génère une vidéo par un provider dont l'API `/videos` est asynchrone
//! (soumission, interrogation, téléchargement ; style OpenAI Sora) et l'écrit dans l'espace de
//! travail de la session. Même modèle de sécurité qu'`image_generate` :
//! - **Carte d'approbation à chaque vidéo** (`video_generate:<modèle>`), « session » mais jamais
//!   « toujours » ; refusé aux sous-agents et aux scripts `execute_code`.
//! - **Le provider vient de l'usage `video`** (`routing.video`, jamais `routing.default`) : un alias
//!   déclaré chez un provider `openai-compatible` avec son `base_url` et sa clé. Jamais d'URL libre.
//! - **Bornes** : `media.video.max_per_session`, `media.video.max_per_hour` (comptées à l'envoi),
//!   taille et durée au plus celles de `media.video.size` / `media.video.seconds`, octets reçus au
//!   plus `media.video.max_bytes`, délai total `media.video.timeout_s`.
//! - **Écriture** : `videos/<nom>.<ext>` par `write_bytes` du démon ; l'extension vient des OCTETS
//!   reçus (mp4, mov, webm) ; ce qui n'est pas une vidéo n'est pas écrit.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neo_core::media::sniff_video;
use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use neo_store::config::{parse_video_size, Config};
use neo_store::Store;
use neo_tools::bytes_client::{write_all, BytesError};
use neo_tools::client::ToolClient;
use neo_tools::image_api::Billed;
use neo_tools::proxy::{display, RootsView};
use serde_json::{json, Value};

use super::image_generate::{available_alias, target_of};
use super::model_usage::{explicit_model, record_media};
use super::AgentLink;

pub const TOOL_NAME: &str = "video_generate";

const MAX_PROMPT_CHARS: usize = 4_000;
const MAX_NAME_CHARS: usize = 60;
const SESSIONS_TRACKED: usize = 2_048;
const PREVIEW_CHARS: usize = 300;

#[derive(Default)]
struct Counts {
    per_session: HashMap<String, u32>,
    order: VecDeque<String>,
    hourly: VecDeque<Instant>,
}

pub struct VideoGenerateTool {
    client: Arc<ToolClient>,
    store: Store,
    link: Arc<AgentLink>,
    config: Arc<Config>,
    home: PathBuf,
    roots: Arc<dyn RootsView>,
    counts: Mutex<Counts>,
}

/// Vrai quand l'usage `video` peut servir (alias déclaré, provider openai-compatible, clé).
pub fn available(config: &Config, home: &std::path::Path) -> bool {
    config
        .routing
        .video
        .as_deref()
        .is_some_and(|a| available_alias(config, home, a))
}

/// Nom de fichier assaini : lettres, chiffres, `.`, `_`, `-`, sans point en tête ni extension (celle
/// des octets reçus est ajoutée), 60 caractères au plus. Vide : le nom par défaut.
fn clean_name(raw: &str) -> String {
    let stem = raw.trim().rsplit(['/', '\\']).next().unwrap_or("");
    let stem = match stem.rsplit_once('.') {
        // An extension the model gave is dropped: the bytes decide.
        Some((s, e))
            if !s.is_empty() && e.len() <= 5 && e.bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            s
        }
        _ => stem,
    };
    let mut out = String::new();
    let mut last_dash = false;
    for c in stem.chars() {
        let ok = c.is_ascii_alphanumeric() || c == '_' || c == '-';
        if ok {
            out.push(c);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.chars().count() >= MAX_NAME_CHARS {
            break;
        }
    }
    out.trim_matches(['-', '_']).to_owned()
}

impl VideoGenerateTool {
    pub fn new(
        client: Arc<ToolClient>,
        store: Store,
        link: Arc<AgentLink>,
        config: Arc<Config>,
        home: PathBuf,
        roots: Arc<dyn RootsView>,
    ) -> VideoGenerateTool {
        VideoGenerateTool {
            client,
            store,
            link,
            config,
            home,
            roots,
            counts: Mutex::new(Counts::default()),
        }
    }

    /// The size asked: the configured one by default, a smaller or equal (in pixels) one on request.
    fn size_of(&self, args: &Value) -> Result<String, String> {
        let cfg = &self.config.media.video.size;
        let Some(want) = args
            .get("size")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(cfg.clone());
        };
        let (w, h) = parse_video_size(want)
            .ok_or_else(|| "`size` must be WIDTHxHEIGHT, each between 256 and 4096".to_owned())?;
        let (cw, ch) = parse_video_size(cfg).unwrap_or((1280, 720));
        if u64::from(w) * u64::from(h) > u64::from(cw) * u64::from(ch) {
            return Err(format!(
                "`size` is larger than the limit of this server ({cfg})"
            ));
        }
        Ok(format!("{w}x{h}"))
    }

    /// The duration asked: the configured one by default, a shorter or equal one on request.
    fn seconds_of(&self, args: &Value) -> Result<u32, String> {
        let cfg = self.config.media.video.seconds;
        match args.get("seconds") {
            None | Some(Value::Null) => Ok(cfg),
            Some(v) => {
                let n =
                    v.as_u64().filter(|n| (1..=60).contains(n)).ok_or_else(|| {
                        "`seconds` must be a whole number between 1 and 60".to_owned()
                    })? as u32;
                if n > cfg {
                    return Err(format!(
                        "`seconds` is longer than the limit of this server ({cfg} s)"
                    ));
                }
                Ok(n)
            }
        }
    }

    /// Reserves one video against the session and hourly budgets; `Err` when either is spent.
    fn reserve(&self, session: &str) -> Result<u32, String> {
        let s = &self.config.media.video;
        let mut c = self.counts.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        while c
            .hourly
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(3600))
        {
            c.hourly.pop_front();
        }
        let used = c.per_session.get(session).copied().unwrap_or(0);
        if used >= s.max_per_session {
            return Err(format!(
                "video limit reached for this session ({} videos, media.video.max_per_session)",
                s.max_per_session
            ));
        }
        if c.hourly.len() >= s.max_per_hour as usize {
            return Err(format!(
                "video limit reached for this hour ({} videos, media.video.max_per_hour); try again later",
                s.max_per_hour
            ));
        }
        if !c.per_session.contains_key(session) {
            c.order.push_back(session.to_owned());
            while c.order.len() > SESSIONS_TRACKED {
                if let Some(old) = c.order.pop_front() {
                    c.per_session.remove(&old);
                }
            }
        }
        c.per_session.insert(session.to_owned(), used + 1);
        c.hourly.push_back(now);
        Ok(s.max_per_session - used - 1)
    }
}

#[async_trait::async_trait]
impl Tool for VideoGenerateTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        let m = &self.config.media.video;
        json!({
            "name": TOOL_NAME,
            "description": format!(
                "Generate ONE short video from a text prompt with the server's video model and save \
                 it in the session workspace (videos/<name>.mp4); returns its path. It can take \
                 several minutes and costs money: the user is asked to approve each video, and the \
                 number of videos per session and per hour is limited ({} per session). Default size \
                 {}, default duration {} s.",
                m.max_per_session, m.size, m.seconds
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "prompt": {"type": "string", "description": "What the video shows."},
                    "size": {"type": "string",
                        "description": "WIDTHxHEIGHT, not larger than the default (e.g. 640x360)."},
                    "seconds": {"type": "integer",
                        "description": "Duration in seconds, not longer than the default."},
                    "filename": {"type": "string",
                        "description": "Optional file name without extension (letters, digits, - and _)."}
                },
                "required": ["prompt"],
                "additionalProperties": false
            }
        })
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("");
        let alias = self.config.routing.video.as_deref().unwrap_or("?");
        let size = self
            .size_of(args)
            .unwrap_or_else(|_| self.config.media.video.size.clone());
        let seconds = self
            .seconds_of(args)
            .unwrap_or(self.config.media.video.seconds);
        let mut shown: String = prompt.chars().take(PREVIEW_CHARS).collect();
        if prompt.chars().count() > PREVIEW_CHARS {
            shown.push('…');
        }
        Some(ApprovalSpec {
            command: format!(
                "video_generate {} ({size}, {seconds}s, paid)",
                display(alias)
            ),
            description: format!(
                "Generate one video with the paid model {} and save it in the session workspace. \
                 Prompt starts with: {}",
                display(alias),
                display(&shown)
            ),
            pattern_key: format!("video_generate:{alias}"),
            allow_session: true,
            allow_permanent: false,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let prompt: String = args
            .get("prompt")
            .and_then(Value::as_str)
            .map(|p| {
                p.chars()
                    .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
                    .collect::<String>()
            })
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty() && p.chars().count() <= MAX_PROMPT_CHARS)
            .ok_or_else(|| {
                format!("invalid arguments: `prompt` must be a non-empty string of at most {MAX_PROMPT_CHARS} characters")
            })?;
        let size = self.size_of(&args)?;
        let seconds = self.seconds_of(&args)?;
        let name = match args.get("filename") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => clean_name(s),
            Some(_) => return Err("invalid arguments: `filename` must be a string".to_owned()),
        };

        let chosen = explicit_model(
            &self.store,
            &self.config,
            &self.link,
            &ctx.session_id,
            "video",
        )
        .await
        .ok_or_else(|| "no model is set for the usage `video` (routing.video)".to_owned())?;
        let target = target_of(&self.config, &self.home, Some(&chosen.alias))
            .await
            .ok_or_else(|| {
                "the video provider is not usable: it must be openai-compatible, with an API key \
                 (api_key_env) that is set"
                    .to_owned()
            })?;

        // Budget first, then the request: a failed request still counts (it may be billed).
        let left = self.reserve(&ctx.session_id)?;
        let m = &self.config.media.video;
        let timeout = Duration::from_secs(m.timeout_s);
        let req = neo_tools::video_api::VideoRequest {
            base_url: &target.base_url,
            key: &target.key,
            headers: &target.headers,
            query: &target.query,
            model_id: &target.model_id,
            prompt: &prompt,
            size: &size,
            seconds,
            max_bytes: m.max_bytes as usize,
            timeout,
            poll: Duration::from_secs(m.poll_s),
            site: self
                .config
                .web
                .policy
                .build()
                .ok()
                .filter(|p| !p.is_empty())
                .map(Arc::new),
        };
        let mut billed = Billed::default();
        let answer = tokio::select! {
            biased;
            _ = ctx.cancel.cancelled() => Err("the video generation was interrupted".to_owned()),
            r = tokio::time::timeout(timeout, neo_tools::video_api::generate(&req, &mut billed)) => match r {
                Ok(r) => r,
                Err(_) => Err(format!("the video provider did not finish within {} s", timeout.as_secs())),
            },
        };
        // Recorded before anything can fail: a billed answer is a cost, whatever happens to the file.
        if answer.is_ok() || billed != Billed::default() {
            record_media(&self.store, &ctx.session_id, &target.alias, billed).await;
        }
        let bytes = answer?;
        let kind = sniff_video(&bytes)
            .ok_or_else(|| "the provider returned something that is not a video".to_owned())?;
        let stem = if name.is_empty() {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("video-{secs}-{}", m.max_per_session - left)
        } else {
            name
        };
        let rel = format!("videos/{stem}.{}", kind.extension());
        let path = format!("@workspace/{rel}");
        write_all(
            &self.client,
            &ctx.session_id,
            &path,
            self.roots.grants_for(&ctx.session_id),
            &bytes,
            &ctx.cancel,
        )
        .await
        .map_err(|e| match e {
            BytesError::TooLarge => "the video is too large to save".to_owned(),
            BytesError::Failed(m) => format!("the video could not be saved ({m})"),
            BytesError::Unavailable(m) => format!("the video could not be saved ({m})"),
        })?;
        let app_path = format!("/workspace/{}/{rel}", ctx.session_id);
        // The file is written: show it in the artifacts too (best effort, a failure changes nothing).
        let artifact = super::artifact::publish_media(
            &self.store,
            &ctx.session_id,
            "video",
            if prompt.is_empty() { &stem } else { &prompt },
            &app_path,
        )
        .await;
        let mut v = json!({
            "ok": true,
            "path": path,
            "app_path": app_path,
            "mime": kind.mime(),
            "bytes": bytes.len(),
            "size_requested": size,
            "seconds_requested": seconds,
            "model": target.alias,
            "videos_left_this_session": left,
        });
        if let Some(a) = artifact {
            v["artifact"] = a;
        }
        Ok(ToolOutput {
            content: v.to_string(),
            truncated: false,
        })
    }
}
