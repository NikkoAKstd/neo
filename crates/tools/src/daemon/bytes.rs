//! `read_bytes` et `write_bytes` : octets bruts d'un fichier de l'espace de travail de
//! la session ou d'une racine de l'hôte.
//!
//! Ce ne sont PAS des outils du modèle : le registre du serveur ne les liste pas (comme
//! `roots_info`), seul le code du serveur les envoie (images des artefacts, `vision_analyze`,
//! `image_generate`). Ils partagent les garanties des outils fichiers : espace de travail de la
//! session ou racine accordée (`hroots`), `openat2` BENEATH, aucun lien suivi sur une racine,
//! liste de refus des fichiers sensibles, racine `ro` refusée en écriture, quota d'écriture et
//! budget horaire des racines (c'est `Workspace::write_atomic` qui écrit : rien n'est dupliqué).
//!
//! Un message du protocole fait 1 Mio au plus : les octets passent en base64 par tranches.
//! - `read_bytes {path, offset, len?}` -> `{"size", "offset", "eof", "data"}` ; `len` est bornée à
//!   [`READ_CHUNK`] ; un fichier de plus de [`READ_MAX_BYTES`] est refusé (« too large »).
//! - `write_bytes {path, data, total, offset?, upload?}` : sans `upload`, `data` est le fichier
//!   entier (`offset` 0 et `total` = sa taille). Avec `upload` (identifiant choisi par le serveur),
//!   les tranches arrivent dans l'ordre (`offset` = octets déjà reçus) ; la dernière valide le
//!   fichier d'un coup (écriture atomique). Au plus [`UPLOADS_MAX`] envois en cours, abandonnés
//!   après [`UPLOAD_IDLE`] sans tranche ; au plus [`WRITE_MAX_BYTES`] octets par fichier.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};

use super::files::take_grants;
use super::server::{CallCtx, ExecCall};
use super::workspace::{FsError, Stop, WorkspaceRoot};
use super::Output;

pub const READ_BYTES: &str = "read_bytes";
pub const WRITE_BYTES: &str = "write_bytes";

/// Octets bruts rendus par un appel de lecture (le message final reste sous `OUTPUT_CAP`).
pub const READ_CHUNK: usize = 256 * 1024;
/// Plus gros fichier lu : 20 Mio.
pub const READ_MAX_BYTES: u64 = 20 * 1024 * 1024;
/// Octets bruts acceptés dans un appel d'écriture.
pub const WRITE_CHUNK: usize = 256 * 1024;
/// Plus gros fichier écrit : 10 Mio.
pub const WRITE_MAX_BYTES: u64 = 10 * 1024 * 1024;
/// Plafond absolu d'un fichier lu ou écrit « en grand » (médias du Studio) : 1 Gio. La borne de configuration
/// (`media.studio.max_mb`) est jugée par le serveur, le seul client de ces ordres.
pub const LARGE_MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// Envois « en grand » (au-delà de [`WRITE_MAX_BYTES`]) en cours en même temps : un seul, le démon garde le fichier
/// en mémoire jusqu'à sa validation.
pub const LARGE_UPLOADS_MAX: usize = 1;
/// Envois par tranches en cours en même temps (mémoire bornée : 4 x 10 Mio au plus).
pub const UPLOADS_MAX: usize = 4;
/// Un envoi sans nouvelle tranche depuis ce temps est abandonné.
pub const UPLOAD_IDLE: Duration = Duration::from_secs(60);

/// Vrai pour les ordres de ce module.
pub fn is_bytes_tool(name: &str) -> bool {
    name == READ_BYTES || name == WRITE_BYTES
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    path: String,
    #[serde(default)]
    offset: u64,
    len: Option<usize>,
    /// Fichier jusqu'à [`LARGE_MAX_BYTES`] (lecture en flux d'un média) au lieu de [`READ_MAX_BYTES`].
    #[serde(default)]
    large: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    path: String,
    /// Base64 (alphabet standard, avec remplissage).
    data: String,
    total: u64,
    #[serde(default)]
    offset: u64,
    upload: Option<String>,
}

struct Upload {
    path: String,
    buf: Vec<u8>,
    total: u64,
    last: Instant,
}

pub struct BytesRunner {
    root: Arc<WorkspaceRoot>,
    uploads: Arc<Mutex<HashMap<(String, String), Upload>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn failure(message: impl Into<String>) -> Output {
    Output {
        ok: false,
        content: message.into(),
        truncated: false,
    }
}

fn success(v: Value) -> Output {
    Output {
        ok: true,
        content: v.to_string(),
        truncated: false,
    }
}

fn describe(e: &FsError) -> String {
    match e {
        FsError::InvalidArgument(m) => format!("invalid arguments: {m}"),
        other => other.to_string(),
    }
}

/// Un identifiant d'envoi : `[A-Za-z0-9_-]{1,64}`.
fn valid_upload_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl BytesRunner {
    pub fn new(root: Arc<WorkspaceRoot>) -> BytesRunner {
        BytesRunner {
            root,
            uploads: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn exec(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
        let mut args = call.args;
        let grants = match take_grants(&mut args) {
            Ok(g) => g,
            Err(m) => return Ok(failure(m)),
        };
        let root = self.root.clone();
        let uploads = self.uploads.clone();
        let session = call.session_id;
        let tool = call.tool;
        let stop = Stop::from_token(ctx.cancel.clone());
        tokio::task::spawn_blocking(move || match tool.as_str() {
            READ_BYTES => read(&root, &session, args, grants.as_deref()),
            WRITE_BYTES => write(&root, &uploads, &session, args, grants.as_deref(), &stop),
            _ => failure("unknown tool"),
        })
        .await
        .map_err(|_| "internal_error".to_string())
    }
}

fn parse<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, Output> {
    serde_json::from_value(args).map_err(|e| failure(format!("invalid arguments: {e}")))
}

fn read(
    root: &WorkspaceRoot,
    session: &str,
    args: Value,
    grants: Option<&[neo_core::profile_policy::RootGrant]>,
) -> Output {
    let a: ReadArgs = match parse(args) {
        Ok(a) => a,
        Err(o) => return o,
    };
    let (ws, rel, _) = match root.target_in(session, &a.path, grants) {
        Ok(t) => t,
        Err(e) => return failure(describe(&e)),
    };
    let len = a.len.unwrap_or(READ_CHUNK).clamp(1, READ_CHUNK);
    match ws.read_bytes(
        &rel,
        a.offset,
        len,
        if a.large {
            LARGE_MAX_BYTES
        } else {
            READ_MAX_BYTES
        },
    ) {
        Ok(r) => {
            let end = a.offset.saturating_add(r.data.len() as u64);
            success(json!({
                "size": r.size,
                "offset": a.offset,
                "eof": end >= r.size,
                "data": B64.encode(&r.data),
            }))
        }
        Err(e) => failure(describe(&e)),
    }
}

fn write(
    root: &WorkspaceRoot,
    uploads: &Mutex<HashMap<(String, String), Upload>>,
    session: &str,
    args: Value,
    grants: Option<&[neo_core::profile_policy::RootGrant]>,
    stop: &Stop,
) -> Output {
    let a: WriteArgs = match parse(args) {
        Ok(a) => a,
        Err(o) => return o,
    };
    // Au-delà de 10 Mio : seulement par tranches (`upload`), jusqu'à `LARGE_MAX_BYTES`.
    let large = a.total > WRITE_MAX_BYTES;
    if a.total > LARGE_MAX_BYTES || (large && a.upload.is_none()) {
        return failure(format!(
            "invalid arguments: file too large ({WRITE_MAX_BYTES} bytes at most)"
        ));
    }
    // Longueur base64 bornée avant de décoder : jamais de grosse allocation sur un message hostile.
    if a.data.len() > WRITE_CHUNK / 3 * 4 + 8 {
        return failure("invalid arguments: `data` is too large for one call");
    }
    let data = match B64.decode(a.data.as_bytes()) {
        Ok(d) if d.len() <= WRITE_CHUNK => d,
        _ => return failure("invalid arguments: `data` is not valid base64 or too large"),
    };
    let (ws, rel, _) = match root.target_in(session, &a.path, grants) {
        Ok(t) => t,
        Err(e) => return failure(describe(&e)),
    };
    // Refus connus d'avance (racine `ro`, chemin sensible) : rien n'est gardé.
    if let Err(e) = ws.precheck_write(&rel) {
        if let Some(id) = &a.upload {
            lock(uploads).remove(&(session.to_string(), id.clone()));
        }
        return failure(describe(&e));
    }
    let commit = |bytes: &[u8]| match ws.write_atomic(&rel, bytes, stop) {
        Ok(()) => success(json!({"written": bytes.len(), "done": true})),
        Err(e) => failure(describe(&e)),
    };
    let Some(id) = a.upload else {
        if a.offset != 0 || data.len() as u64 != a.total {
            return failure("invalid arguments: without `upload`, `data` must be the whole file");
        }
        return commit(&data);
    };
    if !valid_upload_id(&id) {
        return failure("invalid arguments: `upload` is not a valid identifier");
    }
    let key = (session.to_string(), id);
    let mut map = lock(uploads);
    let now = Instant::now();
    map.retain(|_, u| now.duration_since(u.last) < UPLOAD_IDLE);
    if a.offset == 0 {
        if !map.contains_key(&key) && map.len() >= UPLOADS_MAX {
            return failure("too many uploads in progress; retry later");
        }
        if large
            && !map.contains_key(&key)
            && map.values().filter(|u| u.total > WRITE_MAX_BYTES).count() >= LARGE_UPLOADS_MAX
        {
            return failure("too many uploads in progress; retry later");
        }
        map.insert(
            key.clone(),
            Upload {
                path: a.path.clone(),
                buf: Vec::with_capacity((a.total as usize).min(WRITE_MAX_BYTES as usize)),
                total: a.total,
                last: now,
            },
        );
    }
    let Some(up) = map.get_mut(&key) else {
        return failure("unknown or expired upload");
    };
    if up.path != a.path || up.total != a.total || up.buf.len() as u64 != a.offset {
        map.remove(&key);
        return failure("invalid arguments: upload chunks must come in order for one file");
    }
    if up.buf.len() as u64 + data.len() as u64 > up.total {
        map.remove(&key);
        return failure("invalid arguments: more bytes than `total`");
    }
    up.buf.extend_from_slice(&data);
    up.last = now;
    if (up.buf.len() as u64) < up.total {
        return success(json!({"written": up.buf.len(), "done": false}));
    }
    let done = map.remove(&key).map(|u| u.buf).unwrap_or_default();
    drop(map);
    commit(&done)
}
