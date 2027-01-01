//! Profils (« bots » de hermes-conduit) : identifiants, `profile.yaml` et
//! validation d'import. Contrat : `docs/fr/contributing/contract/bot-profiles.md`.
//!
//! Ce module ne touche pas au disque : il valide et normalise.

use serde_json::{json, Map, Value};

/// Le profil racine intégré.
pub const DEFAULT_PROFILE: &str = "default";
/// Le nom sous lequel l'agent racine est montré. Accepté partout où l'on saisit un nom ; l'identifiant
/// enregistré reste [`DEFAULT_PROFILE`] (base, dossiers, sockets : rien à migrer).
pub const DEFAULT_PROFILE_NAME: &str = "neo";
/// Longueur maximale d'un identifiant (upstream : `^[a-z0-9][a-z0-9_-]{0,63}$`).
pub const PROFILE_ID_MAX: usize = 64;
/// Noms réservés (hors `default`, qui reste valide comme profil racine ; `neo` le désigne, voir
/// [`normalize_profile_name`]).
pub const RESERVED_NAMES: [&str; 6] = ["neo", "hermes", "test", "tmp", "root", "sudo"];
/// Seule clé de `ui_meta` exposée, comme upstream.
pub const UI_META_BOTS_KEY: &str = "neo-bots";
/// Son nom dans les profils exportés avant le renommage.
const OLD_UI_META_BOTS_KEY: &str = "hermes-bots";

/// Requests shown in an empty conversation with this agent, at most, and the longest of them.
const MAX_EXAMPLES: usize = 4;
const MAX_EXAMPLE_CHARS: usize = 200;

const PROFILE_YAML_KEYS: [&str; 7] = [
    "examples",
    "description",
    "description_auto",
    "display_name",
    "previous_names",
    "ui_meta",
    "_ui_meta_revisions",
];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProfileError {
    #[error("profile name cannot be empty")]
    Empty,
    #[error(
        "{name:?} is not a valid profile name. Use lowercase letters, numbers, '-' or '_', \
         starting with a letter or number, up to 64 characters (for example: {suggestion})"
    )]
    InvalidName { name: String, suggestion: String },
    #[error("profile name {0:?} is reserved; pick a different name")]
    Reserved(String),
    #[error("cannot import as 'neo' (or 'default'): it is the built-in root profile; specify another name")]
    ImportAsDefault,
    #[error("cannot determine the profile name from the archive; specify one explicitly")]
    NameUndetermined,
    #[error("profile archive must contain exactly one top-level directory")]
    ArchiveRoots,
    #[error("unsafe path in archive: {0:?}")]
    UnsafeArchivePath(String),
}

/// Forme canonique : espaces retirés, minuscules ; `default` insensible à la casse, et `neo` est son
/// autre nom.
pub fn normalize_profile_name(name: &str) -> Result<String, ProfileError> {
    let stripped = name.trim();
    if stripped.is_empty() {
        return Err(ProfileError::Empty);
    }
    let lower = stripped.to_lowercase();
    if lower == DEFAULT_PROFILE_NAME {
        return Ok(DEFAULT_PROFILE.to_string());
    }
    Ok(lower)
}

fn id_is_well_formed(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty()
        && b.len() <= PROFILE_ID_MAX
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
}

/// Valide un identifiant déjà normalisé (strict : aucune majuscule tolérée).
pub fn validate_profile_name(name: &str) -> Result<(), ProfileError> {
    if name == DEFAULT_PROFILE {
        return Ok(());
    }
    if !id_is_well_formed(name) {
        return Err(ProfileError::InvalidName {
            name: name.to_string(),
            suggestion: suggest_profile_name(name),
        });
    }
    if RESERVED_NAMES.contains(&name) {
        return Err(ProfileError::Reserved(name.to_string()));
    }
    Ok(())
}

/// Normalise puis valide ; renvoie l'identifiant canonique.
pub fn canonical_profile_name(name: &str) -> Result<String, ProfileError> {
    let canon = normalize_profile_name(name)?;
    validate_profile_name(&canon)?;
    Ok(canon)
}

/// Identifiant valide dérivé au mieux de `name` (`"My Work"` → `"my-work"`) ;
/// `"my-work"` si rien d'exploitable.
pub fn suggest_profile_name(name: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(c);
        } else {
            pending_dash = true;
        }
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '_');
    let cut: String = trimmed.chars().take(PROFILE_ID_MAX).collect();
    if id_is_well_formed(&cut) {
        cut
    } else {
        "my-work".to_string()
    }
}

/// Métadonnées d'un `profile.yaml`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileMeta {
    /// `examples`: requests written by whoever made the agent.
    pub examples: Vec<String>,
    pub description: String,
    pub description_auto: bool,
    pub display_name: String,
    /// `ui_meta["neo-bots"].title`.
    pub bot_title: String,
    pub previous_names: Vec<String>,
    /// `{"neo-bots": {...}}` ou `{}` ; conservé sans interprétation.
    pub ui_meta: Value,
    /// Révision de chaque clé de `ui_meta` (comparaison-échange du client) : toujours présent,
    /// vide tant qu'aucune clé n'a été écrite.
    pub ui_meta_revisions: std::collections::BTreeMap<String, u64>,
}

impl Default for ProfileMeta {
    fn default() -> Self {
        Self {
            examples: Vec::new(),
            description: String::new(),
            description_auto: false,
            display_name: String::new(),
            bot_title: String::new(),
            previous_names: Vec::new(),
            ui_meta: json!({}),
            ui_meta_revisions: std::collections::BTreeMap::new(),
        }
    }
}

/// Résultat d'une lecture : les métadonnées et les avertissements.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProfileMetaReport {
    pub meta: ProfileMeta,
    pub warnings: Vec<String>,
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_string(),
        _ => String::new(),
    }
}

/// Lit un `profile.yaml`. Ne renvoie jamais d'erreur (comme upstream : un
/// fichier corrompu ne doit pas casser la liste des profils) : le contenu
/// illisible donne les valeurs par défaut et un avertissement.
pub fn parse_profile_meta(yaml: &str) -> ProfileMetaReport {
    let mut report = ProfileMetaReport::default();
    if yaml.trim().is_empty() {
        return report;
    }
    let root: Value = match serde_saphyr::from_str(yaml) {
        Ok(v) => v,
        Err(e) => {
            report
                .warnings
                .push(format!("profile.yaml unreadable: {e}"));
            return report;
        }
    };
    let Value::Object(map) = root else {
        if !root.is_null() {
            report
                .warnings
                .push("profile.yaml is not a mapping; ignored".into());
        }
        return report;
    };
    for key in map.keys() {
        if !PROFILE_YAML_KEYS.contains(&key.as_str()) {
            report
                .warnings
                .push(format!("unknown field in profile.yaml: {key}"));
        }
    }
    let meta = &mut report.meta;
    meta.description = text(map.get("description"));
    if let Some(Value::Array(items)) = map.get("examples") {
        meta.examples = items
            .iter()
            .map(|item| {
                text(Some(item))
                    .trim()
                    .chars()
                    .take(MAX_EXAMPLE_CHARS)
                    .collect::<String>()
            })
            .filter(|e| !e.is_empty())
            .take(MAX_EXAMPLES)
            .collect();
    }
    meta.description_auto = matches!(map.get("description_auto"), Some(Value::Bool(true)));
    meta.display_name = text(map.get("display_name"));
    if let Some(Value::Array(items)) = map.get("previous_names") {
        for item in items {
            let name = text(Some(item));
            if !name.is_empty() && !meta.previous_names.contains(&name) {
                meta.previous_names.push(name);
            }
        }
    }
    if let Some(Value::Object(revs)) = map.get("_ui_meta_revisions") {
        for (k, v) in revs {
            let k = if k == OLD_UI_META_BOTS_KEY {
                UI_META_BOTS_KEY
            } else {
                k
            };
            if let Some(n) = v.as_u64() {
                meta.ui_meta_revisions.insert(k.to_owned(), n);
            } else if v.as_i64().is_some_and(|n| n < 0) {
                meta.ui_meta_revisions.insert(k.to_owned(), 0);
            }
        }
    }
    if let Some(Value::Object(ui)) = map.get("ui_meta") {
        if let Some(Value::Object(bots)) = ui
            .get(UI_META_BOTS_KEY)
            .or_else(|| ui.get(OLD_UI_META_BOTS_KEY))
        {
            meta.bot_title = text(bots.get("title"));
            let mut kept = Map::new();
            kept.insert(UI_META_BOTS_KEY.into(), Value::Object(bots.clone()));
            meta.ui_meta = Value::Object(kept);
        }
    }
    report
}

/// Un chemin d'archive est sûr s'il est relatif, sans `..` ni composant vide,
/// ni lettre de lecteur, ni antislash.
pub fn archive_path_is_safe(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        return false;
    }
    if path.len() >= 2 && path.as_bytes()[1] == b':' {
        return false;
    }
    path.split('/').all(|part| part != ".." && !part.is_empty())
}

/// Valide l'import d'une archive d'après ses dossiers racine et ses chemins,
/// et renvoie l'identifiant canonique du profil à créer.
///
/// `explicit` est le nom demandé par l'appelant ; à défaut, le dossier racine.
pub fn validate_import(
    root_dirs: &[&str],
    paths: &[&str],
    explicit: Option<&str>,
) -> Result<String, ProfileError> {
    if root_dirs.len() != 1 {
        return Err(ProfileError::ArchiveRoots);
    }
    if let Some(bad) = paths.iter().find(|p| !archive_path_is_safe(p)) {
        return Err(ProfileError::UnsafeArchivePath((*bad).to_string()));
    }
    let wanted = explicit
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(root_dirs[0]);
    if wanted.trim().is_empty() {
        return Err(ProfileError::NameUndetermined);
    }
    let canon = canonical_profile_name(wanted)?;
    if canon == DEFAULT_PROFILE {
        return Err(ProfileError::ImportAsDefault);
    }
    Ok(canon)
}
