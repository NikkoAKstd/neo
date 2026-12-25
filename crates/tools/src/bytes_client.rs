//! Côté serveur : lire et écrire des fichiers entiers par les ordres `read_bytes` et `write_bytes`
//! du démon. Le démon applique le confinement ; ce module assemble les tranches de
//! 256 Kio (un message du protocole fait 1 Mio au plus).

use std::sync::atomic::{AtomicU64, Ordering};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use neo_core::profile_policy::RootGrant;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::client::{ToolClient, ToolError};
use crate::daemon::bytes::{LARGE_MAX_BYTES, READ_BYTES, READ_CHUNK, WRITE_BYTES, WRITE_CHUNK};
use crate::proxy::grants_arg;
use crate::wire::Limits;

/// Pourquoi une lecture ou une écriture a échoué.
#[derive(Debug, thiserror::Error)]
pub enum BytesError {
    /// Le fichier dépasse la borne demandée (ou celle du démon).
    #[error("file too large")]
    TooLarge,
    /// Le démon a refusé ou échoué : son texte (sans chemin de l'hôte).
    #[error("{0}")]
    Failed(String),
    /// Le démon est injoignable, occupé, ou l'appel a été interrompu.
    #[error("{0}")]
    Unavailable(String),
}

fn next_call_id() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    format!("bytes-{:x}", N.fetch_add(1, Ordering::Relaxed))
}

fn map(e: ToolError) -> BytesError {
    match e {
        ToolError::Failed(m) if m.contains("too large") => BytesError::TooLarge,
        ToolError::Failed(m) => BytesError::Failed(m),
        other => BytesError::Unavailable(other.to_string()),
    }
}

async fn call(
    client: &ToolClient,
    session: &str,
    tool: &str,
    args: Value,
    cancel: &CancellationToken,
) -> Result<String, BytesError> {
    let (tx, _rx) = mpsc::channel(1);
    client
        .exec_with_cancel(
            session,
            &next_call_id(),
            tool,
            args,
            Limits {
                timeout_s: 20,
                max_output: 512 * 1024,
            },
            tx,
            cancel,
        )
        .await
        .map(|o| o.content)
        .map_err(map)
}

/// Le fichier `path` (chemin de l'espace de travail de `session`, ou `@racine/...`) en entier,
/// `max` octets au plus. `grants` : les racines accordées à la session, comme pour les outils
/// fichiers.
pub async fn read_all(
    client: &ToolClient,
    session: &str,
    path: &str,
    grants: Option<Vec<RootGrant>>,
    max: u64,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, BytesError> {
    let mut out: Vec<u8> = Vec::new();
    let mut size: Option<u64> = None;
    loop {
        let mut args = json!({"path": path, "offset": out.len() as u64, "len": READ_CHUNK});
        grants_arg(&mut args, grants.clone());
        let text = call(client, session, READ_BYTES, args, cancel).await?;
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| BytesError::Failed("the file service sent an unreadable answer".into()))?;
        let total = v["size"].as_u64().unwrap_or(u64::MAX);
        if total > max {
            return Err(BytesError::TooLarge);
        }
        if size.is_some_and(|s| s != total) {
            return Err(BytesError::Failed(
                "the file changed while it was read".into(),
            ));
        }
        size = Some(total);
        let data = B64
            .decode(v["data"].as_str().unwrap_or("").as_bytes())
            .map_err(|_| BytesError::Failed("the file service sent unreadable data".into()))?;
        let eof = v["eof"].as_bool().unwrap_or(false);
        if data.is_empty() && !eof {
            return Err(BytesError::Failed(
                "the file changed while it was read".into(),
            ));
        }
        out.extend_from_slice(&data);
        if out.len() as u64 > total {
            return Err(BytesError::Failed(
                "the file changed while it was read".into(),
            ));
        }
        if eof || out.len() as u64 == total {
            return Ok(out);
        }
    }
}

/// Écrit `data` dans `path` (atomique côté démon : rien n'est visible avant la dernière tranche).
pub async fn write_all(
    client: &ToolClient,
    session: &str,
    path: &str,
    grants: Option<Vec<RootGrant>>,
    data: &[u8],
    cancel: &CancellationToken,
) -> Result<(), BytesError> {
    let total = data.len() as u64;
    if total > crate::daemon::bytes::WRITE_MAX_BYTES {
        return Err(BytesError::TooLarge);
    }
    let upload = (data.len() > WRITE_CHUNK).then(next_call_id);
    let mut sent = 0usize;
    loop {
        let end = (sent + WRITE_CHUNK).min(data.len());
        let mut args = json!({
            "path": path,
            "data": B64.encode(&data[sent..end]),
            "total": total,
            "offset": sent as u64,
        });
        if let Some(id) = &upload {
            args["upload"] = json!(id);
        }
        grants_arg(&mut args, grants.clone());
        call(client, session, WRITE_BYTES, args, cancel).await?;
        sent = end;
        if sent >= data.len() {
            return Ok(());
        }
    }
}

/// Une tranche d'un fichier lu en flux (voir [`read_chunk`]).
pub struct Chunk {
    /// Taille du fichier au moment de la lecture.
    pub size: u64,
    pub data: Vec<u8>,
    pub eof: bool,
}

/// Lit la tranche de `path` qui commence à `offset` (au plus [`READ_CHUNK`] octets) ; un fichier jusqu'à
/// 1 Gio est accepté (`max` borne la taille, comme [`read_all`]). Pour servir un gros média sans le garder en mémoire.
pub async fn read_chunk(
    client: &ToolClient,
    session: &str,
    path: &str,
    offset: u64,
    max: u64,
    cancel: &CancellationToken,
) -> Result<Chunk, BytesError> {
    let mut args = json!({"path": path, "offset": offset, "len": READ_CHUNK, "large": true});
    grants_arg(&mut args, None);
    let text = call(client, session, READ_BYTES, args, cancel).await?;
    let v: Value = serde_json::from_str(&text)
        .map_err(|_| BytesError::Failed("the file service sent an unreadable answer".into()))?;
    let size = v["size"].as_u64().unwrap_or(u64::MAX);
    if size > max.min(LARGE_MAX_BYTES) {
        return Err(BytesError::TooLarge);
    }
    let data = B64
        .decode(v["data"].as_str().unwrap_or("").as_bytes())
        .map_err(|_| BytesError::Failed("the file service sent unreadable data".into()))?;
    let eof = v["eof"].as_bool().unwrap_or(false);
    if data.is_empty() && !eof {
        return Err(BytesError::Failed(
            "the file changed while it was read".into(),
        ));
    }
    Ok(Chunk { size, data, eof })
}

/// Un envoi par tranches d'un fichier de `total` octets (jusqu'à 1 Gio) : on appelle [`Upload::send`] pour
/// chaque tranche d'au plus [`WRITE_CHUNK`] octets, dans l'ordre ; la dernière valide le fichier d'un coup
/// (écriture atomique côté démon).
pub struct Upload<'a> {
    client: &'a ToolClient,
    session: &'a str,
    path: &'a str,
    total: u64,
    id: String,
    sent: u64,
}

impl<'a> Upload<'a> {
    pub fn new(
        client: &'a ToolClient,
        session: &'a str,
        path: &'a str,
        total: u64,
    ) -> Result<Upload<'a>, BytesError> {
        if total == 0 || total > LARGE_MAX_BYTES {
            return Err(BytesError::TooLarge);
        }
        Ok(Upload {
            client,
            session,
            path,
            total,
            id: next_call_id(),
            sent: 0,
        })
    }

    /// Octets déjà envoyés.
    pub fn sent(&self) -> u64 {
        self.sent
    }

    /// Envoie la tranche suivante (jamais plus de [`WRITE_CHUNK`] octets).
    pub async fn send(
        &mut self,
        data: &[u8],
        cancel: &CancellationToken,
    ) -> Result<(), BytesError> {
        if data.is_empty() || data.len() > WRITE_CHUNK || self.sent + data.len() as u64 > self.total
        {
            return Err(BytesError::Failed("invalid upload chunk".into()));
        }
        let mut args = json!({
            "path": self.path,
            "data": B64.encode(data),
            "total": self.total,
            "offset": self.sent,
            "upload": self.id,
        });
        grants_arg(&mut args, None);
        call(self.client, self.session, WRITE_BYTES, args, cancel).await?;
        self.sent += data.len() as u64;
        Ok(())
    }

    /// Tout est-il parti ?
    pub fn complete(&self) -> bool {
        self.sent == self.total
    }
}
