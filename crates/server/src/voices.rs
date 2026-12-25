//! Les voix clonées : un échantillon WAV par voix (`<data_dir>/voices/<id>.wav`) et sa fiche (`<id>.json`),
//! lisibles du seul compte du serveur, visibles et utilisables de leur seul créateur. Le clonage est sans
//! état chez le fournisseur : l'échantillon part avec chaque synthèse (OpenRouter, `input_references`).
//! Jamais d'audio dans les journaux.

use std::io::Write;
use std::path::{Path, PathBuf};

use neo_store::config::Config;
use serde::{Deserialize, Serialize};

/// Le nom qui désigne « ma voix » (la plus récente) ; aucune voix ne peut le porter.
pub const MINE: &str = "mine";
/// Les modèles d'OpenRouter qui clonent à partir d'un extrait.
pub const MODELS: [&str; 2] = ["fish-audio/s2.1-pro", "heygen/heygen-voice-1"];
/// Octets d'un échantillon au plus (limite du fournisseur).
pub const MAX_SAMPLE: usize = 15 * 1024 * 1024;
const MAX_NAME: usize = 40;
const MAX_PER_OWNER: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Voice {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub model: String,
    /// Date de création, qui est celle du consentement (secondes).
    pub created_at: i64,
}

fn dir(home: &Path) -> PathBuf {
    home.join("voices")
}

fn sample_path(home: &Path, id: &str) -> PathBuf {
    dir(home).join(format!("{id}.wav"))
}

/// Les voix de ce propriétaire, la plus récente d'abord.
pub fn list(home: &Path, owner: &str) -> Vec<Voice> {
    let mut out: Vec<Voice> = std::fs::read_dir(dir(home))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read(e.path()).ok())
        .filter_map(|b| serde_json::from_slice::<Voice>(&b).ok())
        .filter(|v| v.owner == owner)
        .collect();
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.name.cmp(&b.name)));
    out
}

/// La voix `wanted` ([`MINE`] ou son nom) et son échantillon.
pub fn find(home: &Path, owner: &str, wanted: &str) -> Result<(Voice, Vec<u8>), String> {
    let all = list(home, owner);
    let names = all
        .iter()
        .map(|v| v.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let found = if wanted.eq_ignore_ascii_case(MINE) {
        all.first()
    } else {
        all.iter()
            .find(|v| v.name.to_lowercase() == wanted.to_lowercase())
    };
    let Some(v) = found else {
        return Err(if all.is_empty() {
            "no voice is recorded: add one in Settings > Models > Voices".to_owned()
        } else {
            format!("unknown voice; the recorded ones are: {names}")
        });
    };
    let sample = std::fs::read(sample_path(home, &v.id))
        .map_err(|_| "the voice sample cannot be read".to_owned())?;
    Ok((v.clone(), sample))
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)?.write_all(bytes)
}

fn new_id() -> Result<String, String> {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).map_err(|_| "no randomness available".to_owned())?;
    Ok(format!(
        "voice_{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    ))
}

/// Enregistre une voix. L'appelant a recueilli le consentement.
pub fn add(home: &Path, owner: &str, name: &str, model: &str, wav: &[u8]) -> Result<Voice, String> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_NAME
        || name.chars().any(char::is_control)
        || name.eq_ignore_ascii_case(MINE)
    {
        return Err(format!(
            "`name` must be 1 to {MAX_NAME} characters and not \"{MINE}\""
        ));
    }
    if !MODELS.contains(&model) {
        return Err("`model` does not clone voices".to_owned());
    }
    if wav.len() > MAX_SAMPLE || wav.len() < 44 || &wav[..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err("the sample must be a WAV file of 15 MB at most".to_owned());
    }
    let mine = list(home, owner);
    if mine.len() >= MAX_PER_OWNER {
        return Err(format!("{MAX_PER_OWNER} voices at most: delete one first"));
    }
    if mine
        .iter()
        .any(|v| v.name.to_lowercase() == name.to_lowercase())
    {
        return Err("a voice already has this name".to_owned());
    }
    let v = Voice {
        id: new_id()?,
        name: name.to_owned(),
        owner: owner.to_owned(),
        model: model.to_owned(),
        created_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    };
    let failed = |_| "the voice could not be saved".to_owned();
    std::fs::create_dir_all(dir(home)).map_err(failed)?;
    write_private(&sample_path(home, &v.id), wav).map_err(failed)?;
    let card = serde_json::to_vec(&v).map_err(|_| "the voice could not be saved".to_owned())?;
    write_private(&dir(home).join(format!("{}.json", v.id)), &card).map_err(failed)?;
    Ok(v)
}

/// Efface une voix de ce propriétaire ; `false` si elle n'est pas à lui.
pub fn remove(home: &Path, owner: &str, id: &str) -> std::io::Result<bool> {
    // L'identifiant vient de la liste : jamais un chemin fabriqué par l'appelant.
    let Some(v) = list(home, owner).into_iter().find(|v| v.id == id) else {
        return Ok(false);
    };
    std::fs::remove_file(sample_path(home, &v.id))?;
    std::fs::remove_file(dir(home).join(format!("{}.json", v.id)))?;
    Ok(true)
}

/// Le provider qui clone : celui nommé `openrouter`, sinon un provider dont l'hôte est `openrouter.ai`,
/// avec sa clé.
pub fn provider(config: &Config, home: &Path) -> Option<String> {
    let providers = config.effective_providers();
    let usable = |n: &str| config.provider_credentials_set(home, n);
    if providers.contains_key("openrouter") && usable("openrouter") {
        return Some("openrouter".to_owned());
    }
    providers
        .iter()
        .find(|(n, p)| {
            let host = p.base_url.split_once("://").map_or("", |(_, r)| r);
            let host = host.split(['/', ':']).next().unwrap_or("");
            host == "openrouter.ai" && usable(n)
        })
        .map(|(n, _)| n.clone())
}

/// La synthèse de `text` avec la voix clonée.
pub async fn speak(
    config: &Config,
    home: &Path,
    voice: &Voice,
    sample: &[u8],
    text: &str,
    timeout: std::time::Duration,
) -> Result<Vec<u8>, String> {
    let no = || "voice cloning needs an OpenRouter provider with its API key".to_owned();
    let name = provider(config, home).ok_or_else(no)?;
    let p = config.effective_providers().remove(&name).ok_or_else(no)?;
    let key = match config.provider_bearer(home, &name).await {
        Ok(Some(k)) => k,
        _ => return Err(no()),
    };
    let extras = config.provider_extras(home, &name).ok_or_else(no)?;
    neo_tools::tts_api::synthesize(&neo_tools::tts_api::SpeechRequest {
        base_url: &p.base_url,
        key: &key,
        headers: &extras.headers,
        query: &extras.query,
        model_id: &voice.model,
        voice: "",
        reference: Some(sample),
        text,
        format: "mp3",
        timeout,
    })
    .await
}
