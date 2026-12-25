//! `image_generate` : génère une image par un provider OpenAI-compatible
//! (`POST <base_url>/images/generations`) et l'écrit dans l'espace de travail de la session.
//!
//! Un coût financier : la sécurité d'abord.
//! - **Carte d'approbation à chaque image** (`image_generate:<modèle>`), qui montre le modèle, la
//!   taille et le début du texte ; la réponse « toujours » n'existe pas, « session » oui (les bornes
//!   ci-dessous continuent de s'appliquer). Refusé aux sous-agents et aux scripts `execute_code`.
//! - **Le provider vient de l'usage `image`** (`routing.image`, jamais `routing.default`) : un alias
//!   déclaré dont le provider est `openai-compatible`, avec son `base_url` et sa clé (`api_key_env`)
//!   de `config.yaml`. Jamais d'URL libre ; sans clé, l'outil n'est pas proposé et l'appel est
//!   refusé. Le modèle doit être permis au profil.
//! - **Bornes** : `media.image.max_per_session` images par session et `media.image.max_per_hour`
//!   pour tout le serveur (comptées à l'envoi : une requête partie est facturable), taille de
//!   l'image demandée au plus celle de `media.image.size`, octets reçus au plus
//!   `media.image.max_bytes`, délai `media.image.timeout_s`.
//! - **Écriture** : `images/<nom assaini>.<ext>` dans l'espace de travail de la session par l'ordre
//!   `write_bytes` du démon (quota, atomicité) ; l'extension vient des OCTETS reçus (png, jpeg,
//!   webp, gif), jamais d'un nom donné ; ce qui n'est pas une image n'est pas écrit. L'outil rend le
//!   chemin virtuel, jamais l'image, ni l'URL ou la réponse du provider, ni un chemin hôte.
//! - Une réponse en `url` (au lieu de `b64_json`) est téléchargée avec la politique SSRF de
//!   `web_fetch`. Rien du texte ni de l'image n'est journalisé.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neo_core::media::sniff_image;
use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use neo_store::config::{parse_image_size, Config, PROVIDER_KIND_OPENAI};
use neo_store::Store;
use neo_tools::bytes_client::{write_all, BytesError};
use neo_tools::client::ToolClient;
use neo_tools::image_api::Billed;
use neo_tools::proxy::{display, RootsView};
use serde_json::{json, Value};

use super::model_usage::{explicit_model, record_media};
use super::AgentLink;

pub const TOOL_NAME: &str = "image_generate";

const MAX_PROMPT_CHARS: usize = 4_000;
const MAX_NAME_CHARS: usize = 60;
/// Sessions dont le décompte est gardé (les plus anciennes sortent).
const SESSIONS_TRACKED: usize = 2_048;
const PREVIEW_CHARS: usize = 300;

#[derive(Default)]
struct Counts {
    per_session: HashMap<String, u32>,
    order: VecDeque<String>,
    hourly: VecDeque<Instant>,
}

pub struct ImageGenerateTool {
    client: Arc<ToolClient>,
    store: Store,
    link: Arc<AgentLink>,
    config: Arc<Config>,
    home: PathBuf,
    roots: Arc<dyn RootsView>,
    counts: Mutex<Counts>,
}

/// Le provider d'une image : où, avec quelle clé, quel identifiant de modèle.
pub(crate) struct Target {
    pub(crate) alias: String,
    pub(crate) model_id: String,
    pub(crate) base_url: String,
    pub(crate) key: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) query: Vec<(String, String)>,
}

/// Vrai quand l'usage `image` peut servir : un alias déclaré, chez un provider `openai-compatible`
/// qui a de quoi s'authentifier (clé présente, ou OAuth configuré).
pub fn available(config: &Config, home: &std::path::Path) -> bool {
    config
        .routing
        .image
        .as_deref()
        .is_some_and(|a| available_alias(config, home, a))
}

pub(crate) async fn target_of(
    config: &Config,
    home: &std::path::Path,
    alias: Option<&str>,
) -> Option<Target> {
    if !available_alias(config, home, alias?) {
        return None;
    }
    let alias = alias?;
    let models = config.effective_models();
    let m = models.get(alias)?;
    let p = config.effective_providers().remove(&m.provider)?;
    let key = config
        .provider_bearer(home, &m.provider)
        .await
        .ok()
        .flatten()
        .filter(|k| !k.trim().is_empty())?;
    let extras = config.provider_extras(home, &m.provider)?;
    Some(Target {
        alias: alias.to_owned(),
        model_id: m.model.clone(),
        base_url: p.base_url.trim_end_matches('/').to_owned(),
        key,
        headers: extras.headers,
        query: extras.query,
    })
}

pub(crate) fn available_alias(config: &Config, home: &std::path::Path, alias: &str) -> bool {
    let models = config.effective_models();
    let providers = config.effective_providers();
    let Some(m) = models.get(alias) else {
        return false;
    };
    providers.get(&m.provider).is_some_and(|p| {
        p.kind == PROVIDER_KIND_OPENAI
            && !p.base_url.trim().is_empty()
            && (p.oauth.is_some() || !p.api_key_env.is_empty())
            && config.provider_credentials_set(home, &m.provider)
    })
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

/// `landscape`, `square` or `portrait` as a WIDTHxHEIGHT with the pixel budget of `cfg` (16:9,
/// multiples of 8, each side within 256..=2048; never more pixels than `cfg`).
fn aspect_size(cfg: &str, aspect: &str) -> Result<String, String> {
    match aspect.trim().to_ascii_lowercase().as_str() {
        "" | "square" => Ok(cfg.to_owned()),
        a @ ("landscape" | "portrait") => {
            let (cw, ch) = parse_image_size(cfg).unwrap_or((1024, 1024));
            let area = f64::from(cw) * f64::from(ch);
            let mut long = (((area * 16.0 / 9.0).sqrt() / 8.0).floor() * 8.0).clamp(256.0, 2048.0);
            let mut short = ((long * 9.0 / 16.0 / 8.0).floor() * 8.0).clamp(256.0, 2048.0);
            while long * short > area && long > 256.0 {
                long -= 8.0;
                short = ((long * 9.0 / 16.0 / 8.0).floor() * 8.0).clamp(256.0, 2048.0);
            }
            let (w, h) = if a == "landscape" {
                (long, short)
            } else {
                (short, long)
            };
            Ok(format!("{}x{}", w as u32, h as u32))
        }
        _ => Err("`aspect_ratio` must be landscape, square or portrait".to_owned()),
    }
}

impl ImageGenerateTool {
    pub fn new(
        client: Arc<ToolClient>,
        store: Store,
        link: Arc<AgentLink>,
        config: Arc<Config>,
        home: PathBuf,
        roots: Arc<dyn RootsView>,
    ) -> ImageGenerateTool {
        ImageGenerateTool {
            client,
            store,
            link,
            config,
            home,
            roots,
            counts: Mutex::new(Counts::default()),
        }
    }

    /// The size asked: the configured one by default, a smaller or equal one on request.
    fn size_of(&self, args: &Value) -> Result<String, String> {
        let cfg = &self.config.media.image.size;
        let Some(want) = args
            .get("size")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            // Upstream's `aspect_ratio`: the same pixel budget as the configured size, reshaped.
            return match args.get("aspect_ratio").and_then(Value::as_str) {
                None => Ok(cfg.clone()),
                Some(a) => aspect_size(cfg, a),
            };
        };
        let (w, h) = parse_image_size(want)
            .ok_or_else(|| "`size` must be WIDTHxHEIGHT, each between 256 and 2048".to_owned())?;
        let (cw, ch) = parse_image_size(cfg).unwrap_or((1024, 1024));
        if u64::from(w) * u64::from(h) > u64::from(cw) * u64::from(ch) {
            return Err(format!(
                "`size` is larger than the limit of this server ({cfg})"
            ));
        }
        Ok(format!("{w}x{h}"))
    }

    /// Reserves one image against the session and hourly budgets; `Err` when either is spent.
    fn reserve(&self, session: &str) -> Result<u32, String> {
        let s = &self.config.media.image;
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
                "image limit reached for this session ({} images, media.image.max_per_session)",
                s.max_per_session
            ));
        }
        if c.hourly.len() >= s.max_per_hour as usize {
            return Err(format!(
                "image limit reached for this hour ({} images, media.image.max_per_hour); try again later",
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
impl Tool for ImageGenerateTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": TOOL_NAME,
            "description": format!(
                "Generate ONE image from a text prompt with the server's image model and save it in \
                 the session workspace (images/<name>.png); returns its path. It costs money: the \
                 user is asked to approve each image, and the number of images per session and per \
                 hour is limited ({} per session). Default size {}.",
                self.config.media.image.max_per_session, self.config.media.image.size
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "prompt": {"type": "string", "description": "What the image shows."},
                    "size": {"type": "string",
                        "description": "WIDTHxHEIGHT, not larger than the default (e.g. 512x512)."},
                    "aspect_ratio": {"type": "string", "enum": ["landscape", "square", "portrait"],
                        "description": "Shape of the image (same pixel budget as the default size); ignored when `size` is given."},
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
        let alias = self.config.routing.image.as_deref().unwrap_or("?");
        let size = self
            .size_of(args)
            .unwrap_or_else(|_| self.config.media.image.size.clone());
        let mut shown: String = prompt.chars().take(PREVIEW_CHARS).collect();
        if prompt.chars().count() > PREVIEW_CHARS {
            shown.push('…');
        }
        Some(ApprovalSpec {
            command: format!("image_generate {} ({size}, paid)", display(alias)),
            description: format!(
                "Generate one image with the paid model {} and save it in the session workspace. \
                 Prompt starts with: {}",
                display(alias),
                display(&shown)
            ),
            pattern_key: format!("image_generate:{alias}"),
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
        let name = match args.get("filename") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => clean_name(s),
            Some(_) => return Err("invalid arguments: `filename` must be a string".to_owned()),
        };

        // The model of the usage `image`: an explicit choice, allowed to the profile, with a key.
        let chosen = explicit_model(
            &self.store,
            &self.config,
            &self.link,
            &ctx.session_id,
            "image",
        )
        .await
        .ok_or_else(|| "no model is set for the usage `image` (routing.image)".to_owned())?;
        let target = target_of(&self.config, &self.home, Some(&chosen.alias))
            .await
            .ok_or_else(|| {
                "the image provider is not usable: it must be openai-compatible, with an API key \
             (api_key_env) that is set"
                    .to_owned()
            })?;

        // Budget first, then the request: a failed request still counts (it may be billed).
        let left = self.reserve(&ctx.session_id)?;
        let timeout = Duration::from_secs(self.config.media.image.timeout_s);
        let req = neo_tools::image_api::ImageRequest {
            base_url: &target.base_url,
            key: &target.key,
            headers: &target.headers,
            query: &target.query,
            model_id: &target.model_id,
            prompt: &prompt,
            size: &size,
            b64_json: self.config.media.image.response_format == "b64_json",
            max_bytes: self.config.media.image.max_bytes as usize,
            timeout,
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
            _ = ctx.cancel.cancelled() => Err("the image generation was interrupted".to_owned()),
            r = tokio::time::timeout(timeout, neo_tools::image_api::generate(&req, &mut billed)) => match r {
                Ok(r) => r,
                Err(_) => Err(format!("the image provider did not answer within {} s", timeout.as_secs())),
            },
        };
        // The type is what the BYTES say; anything else is not written.
        // Recorded before anything can fail: a billed answer is a cost, whatever happens to the file.
        if answer.is_ok() || billed != Billed::default() {
            record_media(&self.store, &ctx.session_id, &target.alias, billed).await;
        }
        let bytes = answer?;
        let kind = sniff_image(&bytes)
            .ok_or_else(|| "the provider returned something that is not an image".to_owned())?;
        let stem = if name.is_empty() {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!(
                "image-{secs}-{}",
                self.config.media.image.max_per_session - left
            )
        } else {
            name
        };
        let rel = format!("images/{stem}.{}", kind.extension());
        // The workspace of the session, whatever folder it works in (`@workspace/...`).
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
            BytesError::TooLarge => "the image is too large to save".to_owned(),
            BytesError::Failed(m) => format!("the image could not be saved ({m})"),
            BytesError::Unavailable(m) => format!("the image could not be saved ({m})"),
        })?;
        let app_path = format!("/workspace/{}/{rel}", ctx.session_id);
        // The file is written: show it in the artifacts too (best effort, a failure changes nothing).
        let artifact = super::artifact::publish_media(
            &self.store,
            &ctx.session_id,
            "image",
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
            "model": target.alias,
            "images_left_this_session": left,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_sanitised_and_extensions_are_dropped() {
        for (raw, want) in [
            ("sunset", "sunset"),
            ("My Sunset!!", "My-Sunset"),
            ("../../etc/passwd", "passwd"),
            ("..\\..\\evil", "evil"),
            ("a/b/c.png", "c"),
            ("photo.jpeg", "photo"),
            ("   ", ""),
            ("", ""),
            (".hidden", "hidden"),
            ("...", ""),
            ("with space and/slash", "slash"),
            ("é à ü", ""),
            ("a\0b\nc", "a-b-c"),
            ("-_x_-", "x"),
        ] {
            assert_eq!(clean_name(raw), want, "{raw:?}");
        }
        let long = "a".repeat(200);
        assert_eq!(clean_name(&long).chars().count(), MAX_NAME_CHARS);
        // Nothing that could leave the folder.
        for raw in ["../x", "/abs/x", "x/../y", "C:\\x", "x\0"] {
            let n = clean_name(raw);
            assert!(
                !n.contains('/') && !n.contains('\\') && !n.contains("..") && !n.contains('\0'),
                "{raw:?}: {n:?}"
            );
        }
    }

    #[test]
    fn aspect_ratios_keep_the_pixel_budget() {
        assert_eq!(aspect_size("1024x1024", "square").unwrap(), "1024x1024");
        let l = aspect_size("1024x1024", "landscape").unwrap();
        let p = aspect_size("1024x1024", "Portrait").unwrap();
        let (lw, lh) = parse_image_size(&l).unwrap();
        let (pw, ph) = parse_image_size(&p).unwrap();
        assert!(lw > lh && ph > pw && (lw, lh) == (ph, pw), "{l} {p}");
        assert!(u64::from(lw) * u64::from(lh) <= 1024 * 1024);
        assert!(u64::from(lw) * u64::from(lh) > 900_000, "{l}");
        assert_eq!(l, "1360x760");
        // A small configured size stays small.
        let (w, h) = parse_image_size(&aspect_size("512x512", "landscape").unwrap()).unwrap();
        assert!(u64::from(w) * u64::from(h) <= 512 * 512);
        assert!(aspect_size("1024x1024", "wide").is_err());
    }
}
