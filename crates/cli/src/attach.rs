//! Les images jointes à un message : gardées dans le dossier de données comme celles de la WebUI, puis nommées
//! dans le texte pour que l'agent les regarde avec `vision_analyze`.

use neo_server::uploads::UploadError;

use crate::engine::Engine;
use crate::{CliError, Result};

/// Garde l'image `data` et rend la ligne qui la désigne au modèle.
pub fn image(engine: &Engine, name: &str, data: Vec<u8>) -> Result<String> {
    let (stored, _) = neo_server::uploads::store_image(
        &engine.config.data_dir,
        name,
        &data,
        neo_server::auth::os_random,
    )
    .map_err(|e| {
        CliError(match e {
            UploadError::TooLarge => "the image is too large".into(),
            UploadError::NotAnImage => "not a PNG, JPEG, GIF or WebP image".into(),
            _ => "the image could not be kept".into(),
        })
    })?;
    Ok(line(&stored))
}

/// The line that names a kept image to the agent.
pub fn line(stored: &str) -> String {
    let prefix = neo_server::uploads::UPLOAD_PREFIX;
    format!(
        "[Attached image: {stored} — Examine it with the vision_analyze tool using image_url: {prefix}{stored}]"
    )
}

#[async_trait::async_trait]
impl crate::input::Images for Engine {
    async fn keep(&self, name: &str, data: Vec<u8>) -> std::result::Result<String, String> {
        if !neo_server::agent_tools::vision::available(&self.config) {
            return Err("no model that sees images is set (routing.vision in config.yaml)".into());
        }
        image(self, name, data).map_err(|e| e.0)
    }
}
