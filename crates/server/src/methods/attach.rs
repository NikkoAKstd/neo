//! `file.attach {session_id, name, data_url}` : dépose un fichier envoyé par l'app dans l'espace de
//! travail de la session (`uploads/<nom>`, par l'ordre `write_bytes` du démon) et rend la
//! référence `@file:` que l'app met dans le message. Forme de `methods_prompt.py` de hermes-agent ;
//! rien n'a été essayé avec l'app réelle. Les images passent par `POST /api/chat/image-upload`
//! (voir [`crate::uploads`]).
//!
//! Écarts assumés :
//! - Seul `data_url` porte les octets : un `path` de l'hôte n'est jamais lu (le serveur ne voit pas
//!   les dossiers de l'hôte), la réponse est 4015.
//! - Au plus [`MAX_ATTACH_BYTES`] octets par fichier (la borne du démon), moins que les 25 Mo que
//!   l'app laisse choisir : au-delà, 4013 et rien n'est écrit.
//! - Un fichier de même nom est remplacé (l'app préfixe déjà un UUID).
//! - Le chemin rendu (`path`) est celui que l'app voit, `/workspace/<session>/uploads/<nom>` ;
//!   `ref_path` et `ref_text` sont relatifs à l'espace de travail, là où le modèle lit.

use std::sync::Arc;

use neo_protocol::RpcError;
use neo_tools::bytes_client::{write_all, BytesError};
use neo_tools::daemon::bytes::WRITE_MAX_BYTES;
use neo_tools::proxy::RootsView;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::{handler, opt_string, params_object, SessionLayer};
use crate::uploads::{decode_data_url, sanitize_name};
use crate::ws::Ctx;

/// Octets d'un fichier attaché.
pub const MAX_ATTACH_BYTES: u64 = WRITE_MAX_BYTES;
/// `path` ou `data_url` manquant, ou `path` d'un dossier de l'hôte (upstream : 4015).
const SOURCE_REQUIRED: i64 = 4015;
/// Fichier trop gros.
const TOO_LARGE: i64 = 4013;
/// Échec de l'écriture (upstream : 5028).
const ATTACH_FAILED: i64 = 5028;

/// Enregistre la méthode de ce module.
pub(super) fn register(d: &mut crate::ws::Dispatcher, layer: &Arc<SessionLayer>) {
    d.register("file.attach", handler(layer, attach));
}

/// Le nom dans l'espace de travail : sans dossier, sans espace (la référence `@file:` n'en a pas).
fn stored_name(raw: &str) -> String {
    let name: String = sanitize_name(raw)
        .chars()
        .map(|c| {
            if c.is_whitespace() || c == '`' {
                '_'
            } else {
                c
            }
        })
        .collect();
    if name.is_empty() {
        "attachment".to_owned()
    } else {
        name
    }
}

async fn attach(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let data_url = opt_string(&p, "data_url")?.filter(|s| !s.trim().is_empty());
    let Some(data_url) = data_url else {
        return Err(RpcError::new(
            SOURCE_REQUIRED,
            "data_url required: a file on the host cannot be read",
        ));
    };
    let s = layer.resolve(&p).await?;
    let (_, data) =
        decode_data_url(data_url.trim()).map_err(|m| RpcError::new(ATTACH_FAILED, m))?;
    if data.len() as u64 > MAX_ATTACH_BYTES {
        return Err(RpcError::new(
            TOO_LARGE,
            format!(
                "file too large ({} MiB at most)",
                MAX_ATTACH_BYTES / (1024 * 1024)
            ),
        ));
    }
    let name = stored_name(&opt_string(&p, "name")?.unwrap_or_default());
    let rel = keep(&layer, &s.stored_id, &name, &data, &ctx.cancel)
        .await
        .map_err(|m| RpcError::new(ATTACH_FAILED, m))?;
    Ok(json!({
        "attached": true,
        "name": name,
        "path": format!("/workspace/{}/{rel}", s.stored_id),
        "ref_path": rel,
        "ref_text": format!("@file:{rel}"),
        "uploaded": true,
    }))
}

/// Écrit un fichier de la personne dans l'espace de travail de `session` ; rend son chemin, relatif à celui-ci.
pub(crate) async fn keep(
    layer: &SessionLayer,
    session: &str,
    name: &str,
    data: &[u8],
    cancel: &CancellationToken,
) -> Result<String, String> {
    let client = layer
        .tools
        .clone()
        .ok_or("files are not available: tools are off")?;
    let rel = format!("uploads/{}", stored_name(name));
    write_all(
        &client,
        session,
        &format!("@workspace/{rel}"),
        layer.roots.grants_for(session),
        data,
        cancel,
    )
    .await
    .map_err(|e| match e {
        BytesError::TooLarge => "file too large".to_owned(),
        BytesError::Failed(m) | BytesError::Unavailable(m) => {
            format!("the file could not be saved ({m})")
        }
    })?;
    Ok(rel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_name_is_one_safe_component_without_spaces() {
        assert_eq!(stored_name("../a b`c.pdf"), "a_b_c.pdf");
        assert_eq!(stored_name(".."), "attachment");
        assert_eq!(stored_name(""), "attachment");
        assert_eq!(
            stored_name("0F0E0D0C-1111-2222-3333-444455556666-my file.txt"),
            "0F0E0D0C-1111-2222-3333-444455556666-my_file.txt"
        );
    }
}
