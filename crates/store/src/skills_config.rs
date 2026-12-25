//! Réglages de la section `skills` : skills fournis (`bundled`), hub (`hub`), curateur
//! (`curator`). Séparés de `config.rs` pour limiter les conflits ; branchés sur
//! [`crate::config::SkillsSettings`].
//!
//! Tous sont **au plancher** de l'outil `config` (voir `config_edit::floor_reason`) : l'agent ne
//! peut ni ouvrir le hub, ni autoriser l'installation, ni allumer le curateur. Défauts prudents :
//! hub fermé, installation interdite, curateur éteint.

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;

/// Hôtes toujours joignables par le hub (liste fixe). Les sources `url` en ajoutent leur hôte.
pub const HUB_FIXED_HOSTS: [&str; 3] = [
    "github.com",
    "raw.githubusercontent.com",
    "codeload.github.com",
];

pub const HUB_MAX_SOURCES: usize = 8;
pub const HUB_TIMEOUT_RANGE: std::ops::RangeInclusive<u64> = 5..=120;
pub const HUB_MAX_FILES_RANGE: std::ops::RangeInclusive<usize> = 1..=50;
pub const HUB_MAX_FILE_BYTES_RANGE: std::ops::RangeInclusive<usize> = 1024..=262_144;
pub const HUB_MAX_TOTAL_BYTES_RANGE: std::ops::RangeInclusive<usize> = 4096..=1_048_576;
pub const HUB_MAX_INDEX_BYTES_RANGE: std::ops::RangeInclusive<usize> = 4096..=2_097_152;
pub const CURATOR_INTERVAL_RANGE: std::ops::RangeInclusive<u32> = 1..=90;
pub const CURATOR_MIN_FAILURES_RANGE: std::ops::RangeInclusive<u32> = 1..=100;
pub const CURATOR_MAX_PROPOSALS_RANGE: std::ops::RangeInclusive<u32> = 1..=20;
pub const CURATOR_MAX_SKILLS_RANGE: std::ops::RangeInclusive<usize> = 1..=50;
pub const CURATOR_MAX_INPUT_RANGE: std::ops::RangeInclusive<usize> = 8_192..=200_000;
pub const CURATOR_MAX_OUTPUT_RANGE: std::ops::RangeInclusive<u32> = 256..=16_000;
pub const CURATOR_TTL_RANGE: std::ops::RangeInclusive<u32> = 1..=365;
pub const CURATOR_ARCHIVE_RANGE: std::ops::RangeInclusive<u32> = 7..=730;

fn invalid(key: &str, text: &str) -> ConfigError {
    ConfigError::Invalid(format!("{key} {text}"))
}

fn check<T: PartialOrd + Copy + std::fmt::Display>(
    key: &str,
    v: T,
    r: &std::ops::RangeInclusive<T>,
) -> Result<(), ConfigError> {
    if r.contains(&v) {
        Ok(())
    } else {
        Err(ConfigError::Invalid(format!(
            "{key} must be in {}..={}",
            r.start(),
            r.end()
        )))
    }
}

/// Skills livrés avec le serveur (`skills.bundled`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkillsBundled {
    /// Copie les skills fournis vers `skills/` au démarrage (jamais d'écrasement d'un skill
    /// modifié ou supprimé). Éteint par défaut : un serveur n'ajoute pas de skills sans qu'on le
    /// demande.
    pub enabled: bool,
    /// Nom (un seul composant) d'un dossier du dossier d'état, lu en plus des skills embarqués
    /// dans le binaire. Absent : ignoré.
    pub dir: String,
}

impl Default for SkillsBundled {
    fn default() -> Self {
        Self {
            enabled: false,
            dir: "bundled-skills".into(),
        }
    }
}

/// Un nom de dossier simple : pas de séparateur, pas de point initial, ASCII sûr.
pub fn plain_dir_name(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !s.contains("..")
}

impl SkillsBundled {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        if !plain_dir_name(&self.dir) || matches!(self.dir.as_str(), "skills" | "memories") {
            return Err(invalid(
                "skills.bundled.dir",
                "must be one plain directory name (letters, digits, - _ .), not `skills` or `memories`",
            ));
        }
        Ok(())
    }
}

/// Une source du hub. Exactement une de `repo` (dépôt GitHub public) ou `url` (index HTTPS).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HubSource {
    /// Identifiant court (`[a-z0-9-]`, 1 à 32), unique.
    pub id: String,
    /// `propriétaire/dépôt` GitHub (fichiers lus sur raw.githubusercontent.com).
    pub repo: String,
    /// Branche, étiquette ou commit du dépôt.
    #[serde(rename = "ref")]
    pub git_ref: String,
    /// Adresse HTTPS d'un index `skills-index.json` (source hors GitHub) : son hôte devient
    /// joignable, lui seul.
    pub url: String,
    /// Chemin de l'index dans le dépôt (source `repo`).
    pub index: String,
    /// Source de confiance : un verdict `caution` s'installe (jamais `dangerous`).
    pub trusted: bool,
}

impl Default for HubSource {
    fn default() -> Self {
        Self {
            id: String::new(),
            repo: String::new(),
            git_ref: "main".into(),
            url: String::new(),
            index: "skills-index.json".into(),
            trusted: false,
        }
    }
}

pub fn valid_source_id(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn repo_part(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub fn valid_repo(s: &str) -> bool {
    matches!(s.split_once('/'), Some((o, r)) if repo_part(o) && repo_part(r) && !r.contains('/'))
}

fn valid_ref(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && !s.contains("..")
        && !s.starts_with('/')
        && !s.ends_with('/')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
}

/// Chemin relatif sûr à l'intérieur d'un dépôt.
pub fn valid_rel_path(s: &str) -> bool {
    (1..=200).contains(&s.len())
        && !s.starts_with('/')
        && s.split('/').all(|c| {
            !c.is_empty()
                && c != "."
                && c != ".."
                && c.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+'))
        })
}

impl HubSource {
    /// Hôte d'une source `url` (minuscules), `None` pour une source `repo`.
    pub fn url_host(&self) -> Option<String> {
        if self.url.is_empty() {
            return None;
        }
        let rest = self.url.strip_prefix("https://")?;
        let host = rest.split(['/', '?', '#']).next()?;
        Some(host.to_ascii_lowercase())
    }

    fn validate(&self, i: usize) -> Result<(), ConfigError> {
        self.validate_at(&format!("skills.hub.sources[{i}]"))
    }

    /// Même contrôle, avec le chemin de clé à citer dans l'erreur (sources du hub de plugins).
    pub(crate) fn validate_at(&self, k: &str) -> Result<(), ConfigError> {
        if !valid_source_id(&self.id) {
            return Err(invalid(
                &format!("{k}.id"),
                "must be 1 to 32 characters among a-z 0-9 -",
            ));
        }
        match (self.repo.is_empty(), self.url.is_empty()) {
            (false, true) => {
                if !valid_repo(&self.repo) {
                    return Err(invalid(
                        &format!("{k}.repo"),
                        "must be `owner/name` (letters, digits, - _ .)",
                    ));
                }
                if !valid_ref(&self.git_ref) {
                    return Err(invalid(
                        &format!("{k}.ref"),
                        "must be a branch, tag or commit (1 to 100 safe characters)",
                    ));
                }
                if !valid_rel_path(&self.index) {
                    return Err(invalid(
                        &format!("{k}.index"),
                        "must be a relative path inside the repository",
                    ));
                }
            }
            (true, false) => {
                let host = self
                    .url_host()
                    .ok_or_else(|| invalid(&format!("{k}.url"), "must start with https://"))?;
                let ok_host = !host.is_empty()
                    && host.len() <= 253
                    && host.contains('.')
                    && host
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
                    && !host.ends_with(|c: char| c.is_ascii_digit())
                    && !self.url.contains(['@', ' ', '\\'])
                    && self.url.len() <= 300;
                if !ok_host {
                    return Err(invalid(
                        &format!("{k}.url"),
                        "must be https://<domain name>/path (no credentials, port or IP address)",
                    ));
                }
            }
            _ => {
                return Err(invalid(k, "needs exactly one of `repo` or `url`"));
            }
        }
        Ok(())
    }
}

/// Le hub de skills (`skills.hub`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkillsHub {
    /// Les routes réseau du hub (recherche, aperçu, scan, mises à jour). Fermé par défaut.
    pub enabled: bool,
    /// L'installation depuis le hub (écrit dans `skills/`, désactivé jusqu'à activation humaine).
    /// Interdite par défaut.
    pub install_enabled: bool,
    pub sources: Vec<HubSource>,
    /// Délai total d'une requête, secondes.
    pub timeout_s: u64,
    /// Fichiers d'un skill téléchargé, au plus.
    pub max_files: usize,
    /// Taille maximale d'un fichier téléchargé, octets.
    pub max_file_bytes: usize,
    /// Taille totale maximale d'un skill téléchargé, octets.
    pub max_total_bytes: usize,
    /// Taille maximale d'un index de source, octets.
    pub max_index_bytes: usize,
}

impl Default for SkillsHub {
    fn default() -> Self {
        Self {
            enabled: false,
            install_enabled: false,
            sources: Vec::new(),
            timeout_s: 30,
            max_files: 30,
            max_file_bytes: 131_072,
            max_total_bytes: 524_288,
            max_index_bytes: 524_288,
        }
    }
}

impl SkillsHub {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        check("skills.hub.timeout_s", self.timeout_s, &HUB_TIMEOUT_RANGE)?;
        check("skills.hub.max_files", self.max_files, &HUB_MAX_FILES_RANGE)?;
        check(
            "skills.hub.max_file_bytes",
            self.max_file_bytes,
            &HUB_MAX_FILE_BYTES_RANGE,
        )?;
        check(
            "skills.hub.max_total_bytes",
            self.max_total_bytes,
            &HUB_MAX_TOTAL_BYTES_RANGE,
        )?;
        check(
            "skills.hub.max_index_bytes",
            self.max_index_bytes,
            &HUB_MAX_INDEX_BYTES_RANGE,
        )?;
        if self.sources.len() > HUB_MAX_SOURCES {
            return Err(ConfigError::Invalid(format!(
                "skills.hub.sources has at most {HUB_MAX_SOURCES} entries"
            )));
        }
        let mut seen = std::collections::BTreeSet::new();
        for (i, s) in self.sources.iter().enumerate() {
            s.validate(i)?;
            if !seen.insert(s.id.as_str()) {
                return Err(ConfigError::Invalid(format!(
                    "skills.hub.sources: duplicate id `{}`",
                    s.id
                )));
            }
        }
        Ok(())
    }

    /// Hôtes joignables : la liste fixe plus l'hôte des sources `url`.
    pub fn allowed_hosts(&self) -> Vec<String> {
        let mut v: Vec<String> = HUB_FIXED_HOSTS.iter().map(|s| (*s).to_owned()).collect();
        for s in &self.sources {
            if let Some(h) = s.url_host() {
                if !v.contains(&h) {
                    v.push(h);
                }
            }
        }
        v
    }
}

/// Le curateur de skills (`skills.curator`) : revue périodique en arrière-plan qui PROPOSE
/// seulement ; rien n'est appliqué sans approbation humaine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkillsCurator {
    /// Éteint par défaut (il appelle le modèle : un coût).
    pub enabled: bool,
    /// Un cycle au plus tous les N jours.
    pub interval_days: u32,
    /// Un cycle peut aussi partir plus tôt quand N échecs de skills se sont accumulés depuis le
    /// dernier cycle (jamais avant 1 jour).
    pub min_failures: u32,
    /// Propositions créées par cycle, au plus.
    pub max_proposals: u32,
    /// Skills relus par cycle, au plus.
    pub max_skills_reviewed: usize,
    /// Texte envoyé au modèle par cycle, octets, au plus.
    pub max_input_bytes: usize,
    /// Plafond de sortie du modèle, tokens.
    pub max_output_tokens: u32,
    /// Une proposition non traitée expire après N jours.
    pub proposal_ttl_days: u32,
    /// Un skill jamais utilisé depuis N jours peut être proposé à l'archivage.
    pub archive_unused_days: u32,
}

impl Default for SkillsCurator {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_days: 7,
            min_failures: 5,
            max_proposals: 5,
            max_skills_reviewed: 10,
            max_input_bytes: 60_000,
            max_output_tokens: 4_000,
            proposal_ttl_days: 30,
            archive_unused_days: 90,
        }
    }
}

impl SkillsCurator {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        check(
            "skills.curator.interval_days",
            self.interval_days,
            &CURATOR_INTERVAL_RANGE,
        )?;
        check(
            "skills.curator.min_failures",
            self.min_failures,
            &CURATOR_MIN_FAILURES_RANGE,
        )?;
        check(
            "skills.curator.max_proposals",
            self.max_proposals,
            &CURATOR_MAX_PROPOSALS_RANGE,
        )?;
        check(
            "skills.curator.max_skills_reviewed",
            self.max_skills_reviewed,
            &CURATOR_MAX_SKILLS_RANGE,
        )?;
        check(
            "skills.curator.max_input_bytes",
            self.max_input_bytes,
            &CURATOR_MAX_INPUT_RANGE,
        )?;
        check(
            "skills.curator.max_output_tokens",
            self.max_output_tokens,
            &CURATOR_MAX_OUTPUT_RANGE,
        )?;
        check(
            "skills.curator.proposal_ttl_days",
            self.proposal_ttl_days,
            &CURATOR_TTL_RANGE,
        )?;
        check(
            "skills.curator.archive_unused_days",
            self.archive_unused_days,
            &CURATOR_ARCHIVE_RANGE,
        )
    }
}
