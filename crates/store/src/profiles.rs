//! Registre des profils sur disque. Contrat : `docs/fr/contributing/contract/bot-profiles.md`.
//!
//! Disposition : `default` est la racine de données ; les autres profils sont
//! dans `<racine>/profiles/<id>/` avec `config.yaml`, `profile.yaml`, `SOUL.md`.
//!
//! La `config.yaml` d'un profil ne porte que ce qu'un profil peut changer : `default_model` et,
//! une surcharge de politique (`approvals`, `tools.roots|network|packages`, et
//! `models.allowed` du lot Modèles) AU PLUS aussi ouverte que le global (voir [`crate::profile_policy`]). Tout autre champ est conservé
//! mais ignoré, avec un avertissement (jamais d'échec silencieux, jamais de réglage de sécurité
//! — `server`, `auth`, `tools.socket`… — modifiable depuis un profil).

use crate::config::Config;
use crate::profile::{
    canonical_profile_name, parse_profile_meta, ProfileError, ProfileMeta, DEFAULT_PROFILE,
    DEFAULT_PROFILE_NAME,
};
use crate::profile_policy::{PolicyError, ProfilePolicyDoc};
use neo_core::profile_policy::EffectivePolicy;
use serde_json::Value;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const PROFILES_DIR: &str = "profiles";
pub const PROFILE_CONFIG_FILE: &str = "config.yaml";
pub const PROFILE_META_FILE: &str = "profile.yaml";
pub const SOUL_FILE: &str = "SOUL.md";
/// Taille maximale lue ou écrite pour `SOUL.md`.
pub const MAX_SOUL_BYTES: usize = 32 * 1024;
/// Nombre maximal de profils nommés.
pub const MAX_PROFILES: usize = 32;
const MAX_TEXT_BYTES: usize = 2 * 1024;
/// Taille maximale du `config.yaml` d'un profil lu comme surcharge de politique.
const MAX_CONFIG_BYTES: u64 = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error("profile {0:?} already exists")]
    Exists(String),
    #[error("profile {0:?} does not exist")]
    NotFound(String),
    #[error("{0}")]
    Invalid(String),
    #[error("the built-in profile cannot be deleted")]
    DefaultProtected,
    #[error("io: {0}")]
    Io(#[from] io::Error),
}

/// Ce qu'on sait d'un profil.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileInfo {
    pub name: String,
    pub is_default: bool,
    pub path: PathBuf,
    pub meta: ProfileMeta,
    /// `default_model` de la config du profil (absent : celui de la racine).
    pub default_model: Option<String>,
    pub has_env: bool,
    pub has_soul: bool,
    /// Champs ignorés, fichiers illisibles…
    pub warnings: Vec<String>,
}

/// Demande de création.
#[derive(Debug, Clone, Default)]
pub struct NewProfile {
    pub name: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub soul: Option<String>,
    /// Nom d'un modèle déclaré dans la config racine.
    pub default_model: Option<String>,
    /// La description n'a pas été écrite par une personne (créé par l'agent) : `description_auto`,
    /// que l'app montre comme « à relire ».
    pub description_auto: bool,
}

#[derive(Debug, Clone)]
pub struct ProfileRegistry {
    root: PathBuf,
    /// Longest name of a new agent, when each one needs a Linux account of its own.
    max_name: Option<usize>,
}

impl ProfileRegistry {
    pub fn new(root: impl Into<PathBuf>) -> ProfileRegistry {
        ProfileRegistry {
            root: root.into(),
            max_name: None,
        }
    }

    /// Refuses new names longer than `max` (one tool daemon per agent: `neo-p-<name>` is a Linux user name).
    #[must_use]
    pub fn with_max_name(mut self, max: usize) -> ProfileRegistry {
        self.max_name = Some(max);
        self
    }

    pub fn profiles_dir(&self) -> PathBuf {
        self.root.join(PROFILES_DIR)
    }

    /// Dossier d'un profil (`default` : la racine). `name` doit être canonique.
    pub fn dir(&self, name: &str) -> PathBuf {
        if name == DEFAULT_PROFILE {
            self.root.clone()
        } else {
            self.profiles_dir().join(name)
        }
    }

    /// Vrai pour `default` et pour tout dossier réel (pas un lien) du dossier des profils.
    pub fn exists(&self, name: &str) -> bool {
        let Ok(name) = canonical_profile_name(name) else {
            return false;
        };
        name == DEFAULT_PROFILE || is_real_dir(&self.dir(&name))
    }

    /// Tous les profils : `default` d'abord, puis les autres par nom.
    pub fn list(&self) -> Vec<ProfileInfo> {
        let mut names: Vec<String> = fs::read_dir(self.profiles_dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                // un nom non canonique (majuscules, point initial…) n'est pas un profil
                (canonical_profile_name(&name).ok().as_deref() == Some(name.as_str())
                    && name != DEFAULT_PROFILE
                    && is_real_dir(&e.path()))
                .then_some(name)
            })
            .collect();
        names.sort();
        let mut out = vec![self.read(DEFAULT_PROFILE)];
        out.extend(names.iter().map(|n| self.read(n)));
        out
    }

    pub fn get(&self, name: &str) -> Result<ProfileInfo, RegistryError> {
        let name = canonical_profile_name(name)?;
        if !self.exists(&name) {
            return Err(RegistryError::NotFound(name));
        }
        Ok(self.read(&name))
    }

    fn read(&self, name: &str) -> ProfileInfo {
        let dir = self.dir(name);
        let mut warnings = Vec::new();
        let report = read_text(&dir.join(PROFILE_META_FILE))
            .map(|t| parse_profile_meta(&t))
            .unwrap_or_default();
        warnings.extend(report.warnings);
        let (default_model, cfg_warnings) = match read_text(&dir.join(PROFILE_CONFIG_FILE)) {
            // la racine a sa propre config, lue par `Config::load` : ici seulement les profils nommés
            Some(t) if name != DEFAULT_PROFILE => parse_profile_config(&t),
            _ => (None, Vec::new()),
        };
        warnings.extend(cfg_warnings);
        let mut meta = report.meta;
        if name == DEFAULT_PROFILE && meta.display_name.is_empty() {
            meta.display_name = DEFAULT_PROFILE_NAME.to_string();
        }
        ProfileInfo {
            name: name.to_string(),
            is_default: name == DEFAULT_PROFILE,
            path: dir.clone(),
            meta,
            default_model,
            has_env: is_real_file(&dir.join(".env")),
            has_soul: is_real_file(&dir.join(SOUL_FILE)),
            warnings,
        }
    }

    /// Personnalité du profil (`SOUL.md`), tronquée à [`MAX_SOUL_BYTES`]. Pour `default`, c'est le
    /// `SOUL.md` de la racine : absent tant qu'une personne n'en a pas écrit un (l'app peut le faire
    /// par `profiles.configure`), donc l'invite des sessions `default` reste celle d'avant.
    pub fn soul(&self, name: &str) -> Option<String> {
        let path = self.dir(name).join(SOUL_FILE);
        if !is_real_file(&path) {
            return None;
        }
        let bytes = fs::read(&path).ok()?;
        let bytes = &bytes[..bytes.len().min(MAX_SOUL_BYTES)];
        let text = String::from_utf8_lossy(bytes).trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    /// Crée un profil. `known_models` : les noms de modèles déclarés dans la config racine
    /// (pour refuser un `default_model` inconnu). Tout ou rien : un échec ne laisse rien.
    /// Validations d'une création, sans rien écrire : nom canonique, `default` réservé, tailles,
    /// modèle connu, nombre de profils, profil déjà présent. Rend le nom canonique.
    /// `create` les refait : un appelant qui montre d'abord une carte les appelle avant.
    pub fn check_new(
        &self,
        new: &NewProfile,
        known_models: &[String],
    ) -> Result<String, RegistryError> {
        let name = canonical_profile_name(&new.name)?;
        if name == DEFAULT_PROFILE {
            return Err(RegistryError::Exists(name));
        }
        if let Some(max) = self.max_name.filter(|max| name.len() > *max) {
            return Err(RegistryError::Invalid(format!(
                "agent names are limited to {max} characters here: each agent has a Linux account of its own"
            )));
        }
        for (what, v) in [
            ("display_name", &new.display_name),
            ("description", &new.description),
        ] {
            if v.as_deref()
                .is_some_and(|t| t.len() > MAX_TEXT_BYTES || t.contains('\0'))
            {
                return Err(RegistryError::Invalid(format!(
                    "{what} is too long or invalid"
                )));
            }
        }
        if let Some(soul) = &new.soul {
            if soul.len() > MAX_SOUL_BYTES || soul.contains('\0') {
                return Err(RegistryError::Invalid(format!(
                    "soul is too long or invalid (max {MAX_SOUL_BYTES} bytes)"
                )));
            }
        }
        if let Some(m) = &new.default_model {
            if !known_models.contains(m) {
                return Err(RegistryError::Invalid(format!("unknown model {m:?}")));
            }
        }
        if self.named_count() >= MAX_PROFILES {
            return Err(RegistryError::Invalid(format!(
                "too many profiles (at most {MAX_PROFILES}): delete one first"
            )));
        }
        if self.exists(&name) {
            return Err(RegistryError::Exists(name));
        }
        Ok(name)
    }

    /// Nombre de profils nommés (hors `default`).
    fn named_count(&self) -> usize {
        fs::read_dir(self.profiles_dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| is_real_dir(&e.path()))
            .count()
    }

    pub fn create(
        &self,
        new: NewProfile,
        known_models: &[String],
    ) -> Result<ProfileInfo, RegistryError> {
        let name = self.check_new(&new, known_models)?;
        crate::create_private_dir_all(&self.profiles_dir())?;
        let dir = self.dir(&name);
        // Exclusif : échoue si le dossier existe déjà (même créé en parallèle).
        match fs::DirBuilder::new().create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                return Err(RegistryError::Exists(name))
            }
            Err(e) => return Err(e.into()),
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
        if let Err(e) = self.write_files(&dir, &new) {
            let _ = fs::remove_dir_all(&dir);
            return Err(e.into());
        }
        Ok(self.read(&name))
    }

    fn write_files(&self, dir: &Path, new: &NewProfile) -> io::Result<()> {
        let mut config = String::from("# Profil : seul default_model est pris en compte.\n");
        if let Some(m) = &new.default_model {
            config.push_str(&format!("default_model: {}\n", yaml_scalar(m)));
        }
        write_private(&dir.join(PROFILE_CONFIG_FILE), &config)?;
        let mut meta = String::new();
        if let Some(d) = new
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            meta.push_str(&format!("description: {}\n", yaml_scalar(d)));
            if new.description_auto {
                meta.push_str("description_auto: true\n");
            }
        }
        if let Some(d) = new
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            meta.push_str(&format!("display_name: {}\n", yaml_scalar(d)));
        }
        write_private(&dir.join(PROFILE_META_FILE), &meta)?;
        if let Some(soul) = &new.soul {
            write_private(&dir.join(SOUL_FILE), soul)?;
        }
        Ok(())
    }

    // --- écriture : ce que l'éditeur de bots de l'app modifie ----------------------------------

    fn existing_dir(&self, name: &str) -> Result<(String, PathBuf), RegistryError> {
        let name = canonical_profile_name(name)?;
        if !self.exists(&name) {
            return Err(RegistryError::NotFound(name));
        }
        let dir = self.dir(&name);
        Ok((name, dir))
    }

    /// `profile.yaml` comme table, `{}` s'il est absent, illisible ou n'est pas une table : les clés
    /// inconnues sont donc conservées à la réécriture.
    fn meta_doc(dir: &Path) -> serde_json::Map<String, Value> {
        match read_text(&dir.join(PROFILE_META_FILE))
            .and_then(|t| serde_saphyr::from_str::<Value>(&t).ok())
        {
            Some(Value::Object(m)) => m,
            _ => serde_json::Map::new(),
        }
    }

    fn write_meta_doc(
        dir: &Path,
        doc: &serde_json::Map<String, Value>,
    ) -> Result<(), RegistryError> {
        let yaml = if doc.is_empty() {
            String::new()
        } else {
            serde_saphyr::to_string(&Value::Object(doc.clone()))
                .map_err(|_| RegistryError::Invalid("cannot write profile.yaml".into()))?
        };
        write_atomic(&dir.join(PROFILE_META_FILE), &yaml)?;
        Ok(())
    }

    /// Remplace la persona (`SOUL.md`). Une chaîne vide la vide.
    pub fn set_soul(&self, name: &str, text: &str) -> Result<(), RegistryError> {
        let (_, dir) = self.existing_dir(name)?;
        if text.len() > MAX_SOUL_BYTES || text.contains('\0') {
            return Err(RegistryError::Invalid(format!(
                "soul is too long or invalid (max {MAX_SOUL_BYTES} bytes)"
            )));
        }
        write_atomic(&dir.join(SOUL_FILE), text)?;
        Ok(())
    }

    /// Remplace la description ; écrite par une personne, donc plus « à relire ».
    pub fn set_description(&self, name: &str, text: &str) -> Result<(), RegistryError> {
        let (_, dir) = self.existing_dir(name)?;
        let text = text.trim();
        if text.len() > MAX_TEXT_BYTES || text.contains('\0') {
            return Err(RegistryError::Invalid(
                "description is too long or invalid".into(),
            ));
        }
        let mut doc = Self::meta_doc(&dir);
        if text.is_empty() {
            doc.remove("description");
        } else {
            doc.insert("description".into(), Value::String(text.to_string()));
        }
        doc.remove("description_auto");
        Self::write_meta_doc(&dir, &doc)
    }

    /// Remplace la description par un texte écrit par un modèle : marquée `description_auto: true`
    /// (l'app la montre « à relire »). Un texte vide ne change rien.
    pub fn set_auto_description(&self, name: &str, text: &str) -> Result<(), RegistryError> {
        let (_, dir) = self.existing_dir(name)?;
        let text = text.trim();
        if text.is_empty() || text.len() > MAX_TEXT_BYTES || text.contains('\0') {
            return Err(RegistryError::Invalid(
                "description is empty, too long or invalid".into(),
            ));
        }
        let mut doc = Self::meta_doc(&dir);
        doc.insert("description".into(), Value::String(text.to_string()));
        doc.insert("description_auto".into(), Value::Bool(true));
        Self::write_meta_doc(&dir, &doc)
    }

    /// Fixe (ou retire) le modèle par défaut d'un profil nommé. `known_models` : les modèles déclarés.
    /// Le profil `default` n'a pas de config à lui : son modèle est celui de `config.yaml`.
    pub fn set_default_model(
        &self,
        name: &str,
        model: Option<&str>,
        known_models: &[String],
    ) -> Result<(), RegistryError> {
        let (name, dir) = self.existing_dir(name)?;
        if name == DEFAULT_PROFILE {
            return Err(RegistryError::Invalid(
                "the built-in profile's model is set in config.yaml".into(),
            ));
        }
        if let Some(m) = model {
            if !known_models.iter().any(|k| k == m) {
                return Err(RegistryError::Invalid(format!("unknown model {m:?}")));
            }
        }
        if let Some(m) = model {
            // Un profil à liste `models.allowed` ne prend pas un modèle hors de sa liste.
            if let Ok(Some(doc)) = self.policy_doc(&name) {
                if let Some(list) = doc.models.and_then(|m| m.allowed) {
                    if !list.iter().any(|a| a == m) {
                        return Err(RegistryError::Invalid(format!(
                            "model {m:?} is not in the models.allowed of this profile"
                        )));
                    }
                }
            }
        }
        let path = dir.join(PROFILE_CONFIG_FILE);
        let mut doc = match read_text(&path).and_then(|t| serde_saphyr::from_str::<Value>(&t).ok())
        {
            Some(Value::Object(m)) => m,
            _ => serde_json::Map::new(),
        };
        match model {
            Some(m) => doc.insert("default_model".into(), Value::String(m.to_string())),
            None => doc.remove("default_model"),
        };
        let yaml = if doc.is_empty() {
            String::new()
        } else {
            serde_saphyr::to_string(&Value::Object(doc))
                .map_err(|_| RegistryError::Invalid("cannot write config.yaml".into()))?
        };
        write_atomic(&path, &yaml)?;
        Ok(())
    }

    /// `mcp_servers` de la `config.yaml` d'un profil NOMMÉ (config propre au profil : superposition).
    /// `Ok(None)` : la clé est absente (le profil reprend les serveurs du global) ; `Ok(Some(m))` :
    /// le profil a SES serveurs, qui remplacent ceux du global (`{}` : aucun). `Err` : fichier ou
    /// section illisible, trop de serveurs ou une entrée de forme inconnue ; l'appelant n'offre alors
    /// AUCUN serveur à ce profil (jamais ceux du global). `default` : toujours `Ok(None)`.
    pub fn mcp_servers(
        &self,
        name: &str,
    ) -> Result<Option<std::collections::BTreeMap<String, crate::config::McpServerEntry>>, String>
    {
        let name = canonical_profile_name(name).map_err(|e| e.to_string())?;
        if name == DEFAULT_PROFILE || !self.exists(&name) {
            return Ok(None);
        }
        let path = self.dir(&name).join(PROFILE_CONFIG_FILE);
        if !is_real_file(&path) {
            return Ok(None);
        }
        if fs::metadata(&path).map_or(0, |m| m.len()) > MAX_CONFIG_BYTES {
            return Err("profile config.yaml is too large".into());
        }
        let Some(text) = read_text(&path) else {
            return Ok(None);
        };
        let doc: Value = serde_saphyr::from_str(&text)
            .map_err(|_| "profile config.yaml cannot be read".to_string())?;
        let Some(section) = doc.get("mcp_servers").filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let servers: std::collections::BTreeMap<String, crate::config::McpServerEntry> =
            serde_json::from_value(section.clone())
                .map_err(|_| "profile mcp_servers is invalid".to_string())?;
        if servers.len() > crate::config::MAX_MCP_SERVERS {
            return Err(format!(
                "profile mcp_servers: at most {} servers",
                crate::config::MAX_MCP_SERVERS
            ));
        }
        Ok(Some(servers))
    }

    /// Remplace les serveurs MCP d'un profil NOMMÉ : `Some(map)` écrit `mcp_servers` dans sa
    /// `config.yaml` (il REMPLACE ceux du global, `{}` : aucun), `None` retire la clé (le profil
    /// reprend ceux du global). Les autres clés sont conservées. Validé comme dans le global.
    pub fn set_mcp_servers(
        &self,
        name: &str,
        servers: Option<&std::collections::BTreeMap<String, crate::config::McpServerEntry>>,
    ) -> Result<(), RegistryError> {
        let (name, dir) = self.existing_dir(name)?;
        if name == DEFAULT_PROFILE {
            return Err(RegistryError::Invalid(
                "the built-in profile's MCP servers are the global ones (config.yaml)".into(),
            ));
        }
        let mut map = Self::config_map(&dir).map_err(|e| RegistryError::Invalid(e.to_string()))?;
        match servers {
            None => {
                map.remove("mcp_servers");
            }
            Some(list) => {
                if list.len() > crate::config::MAX_MCP_SERVERS {
                    return Err(RegistryError::Invalid(format!(
                        "at most {} MCP servers",
                        crate::config::MAX_MCP_SERVERS
                    )));
                }
                let v = serde_json::to_value(list)
                    .map_err(|_| RegistryError::Invalid("cannot write mcp_servers".into()))?;
                map.insert("mcp_servers".into(), v);
            }
        }
        let yaml = if map.is_empty() {
            String::new()
        } else {
            serde_saphyr::to_string(&Value::Object(map))
                .map_err(|_| RegistryError::Invalid("cannot write config.yaml".into()))?
        };
        write_atomic(&dir.join(PROFILE_CONFIG_FILE), &yaml)?;
        Ok(())
    }

    /// `http_tools` de la `config.yaml` d'un profil NOMMÉ : ses outils HTTP déclarés (voir
    /// [`crate::http_tools`]). Vide pour `default`, un profil sans la clé ou un fichier illisible
    /// (rien n'est offert dans le doute).
    pub fn http_tools(
        &self,
        name: &str,
    ) -> std::collections::BTreeMap<String, crate::http_tools::HttpToolEntry> {
        let Ok(name) = canonical_profile_name(name) else {
            return Default::default();
        };
        if name == DEFAULT_PROFILE || !self.exists(&name) {
            return Default::default();
        }
        let Ok(map) = Self::config_map(&self.dir(&name)) else {
            return Default::default();
        };
        let Some(section) = map.get("http_tools").filter(|v| !v.is_null()) else {
            return Default::default();
        };
        let parsed: Result<
            std::collections::BTreeMap<String, crate::http_tools::HttpToolEntry>,
            _,
        > = serde_json::from_value(section.clone());
        match parsed {
            Ok(m) if crate::http_tools::validate_all(&m).is_ok() => m,
            _ => Default::default(),
        }
    }

    /// Remplace les outils HTTP d'un profil NOMMÉ (`None` ou vide : retire la clé), après
    /// validation. Les autres clés de la `config.yaml` sont conservées.
    pub fn set_http_tools(
        &self,
        name: &str,
        tools: Option<&std::collections::BTreeMap<String, crate::http_tools::HttpToolEntry>>,
    ) -> Result<(), RegistryError> {
        let (name, dir) = self.existing_dir(name)?;
        if name == DEFAULT_PROFILE {
            return Err(RegistryError::Invalid(
                "HTTP tools belong to a named profile".into(),
            ));
        }
        let mut map = Self::config_map(&dir).map_err(|e| RegistryError::Invalid(e.to_string()))?;
        match tools.filter(|t| !t.is_empty()) {
            None => {
                map.remove("http_tools");
            }
            Some(t) => {
                crate::http_tools::validate_all(t).map_err(RegistryError::Invalid)?;
                let v = serde_json::to_value(t)
                    .map_err(|_| RegistryError::Invalid("cannot write http_tools".into()))?;
                map.insert("http_tools".into(), v);
            }
        }
        let yaml = if map.is_empty() {
            String::new()
        } else {
            serde_saphyr::to_string(&Value::Object(map))
                .map_err(|_| RegistryError::Invalid("cannot write config.yaml".into()))?
        };
        write_atomic(&dir.join(PROFILE_CONFIG_FILE), &yaml)?;
        Ok(())
    }

    // --- droits par profil ---------------------------------------------------------------

    /// La surcharge de politique écrite dans la `config.yaml` du profil : `Ok(None)` pour `default`
    /// (sa politique est le global) et pour un profil sans surcharge ; `Err` quand le fichier existe
    /// mais ne peut pas être lu comme une surcharge (YAML invalide, forme inattendue, trop gros) :
    /// la session n'est alors pas ouverte, jamais ouverte avec une politique devinée.
    pub fn policy_doc(&self, name: &str) -> Result<Option<ProfilePolicyDoc>, PolicyError> {
        let name = canonical_profile_name(name).map_err(|e| PolicyError(e.to_string()))?;
        if name == DEFAULT_PROFILE {
            return Ok(None);
        }
        if !self.exists(&name) {
            return Err(PolicyError(format!("profile {name:?} does not exist")));
        }
        // Lu avec les types de la surcharge (pas via une valeur JSON) : `mode: off` doit rester le
        // mot `off`, que YAML 1.1 lirait comme un booléen.
        let doc = match Self::config_text(&self.dir(&name))? {
            Some(text) => ProfilePolicyDoc::from_yaml(&text)?,
            None => ProfilePolicyDoc::default(),
        };
        Ok((!doc.is_empty()).then_some(doc))
    }

    /// La politique effective d'un profil : `global` combiné à sa surcharge (voir
    /// [`crate::profile_policy`]). Une surcharge qui assouplirait le global est une erreur.
    pub fn effective_policy(
        &self,
        name: &str,
        global: &Config,
    ) -> Result<EffectivePolicy, PolicyError> {
        let doc = self.policy_doc(name)?.unwrap_or_default();
        crate::profile_policy::resolve(global, &doc)
    }

    /// Remplace la surcharge de politique d'un profil nommé (`None` ou document vide : l'efface).
    /// Validée contre `global` AVANT toute écriture ; les autres clés (`default_model`) sont
    /// conservées. Seule une personne l'appelle (route RPC authentifiée) : aucun outil de l'agent.
    pub fn set_policy(
        &self,
        name: &str,
        doc: Option<&ProfilePolicyDoc>,
        global: &Config,
    ) -> Result<(), RegistryError> {
        let (name, dir) = self.existing_dir(name)?;
        if name == DEFAULT_PROFILE {
            return Err(RegistryError::Invalid(
                "the built-in profile's policy is the global one (config.yaml)".into(),
            ));
        }
        let empty = ProfilePolicyDoc::default();
        let doc = doc.unwrap_or(&empty);
        crate::profile_policy::resolve(global, doc)
            .map_err(|e| RegistryError::Invalid(e.to_string()))?;
        let mut map = Self::config_map(&dir).map_err(|e| RegistryError::Invalid(e.to_string()))?;
        // Le modèle par défaut du profil doit rester permis par sa nouvelle liste.
        if let (Some(list), Some(Value::String(d))) = (
            doc.models.as_ref().and_then(|m| m.allowed.as_ref()),
            map.get("default_model"),
        ) {
            if !list.contains(d) {
                return Err(RegistryError::Invalid(format!(
                    "default_model {d:?} of this profile is not in models.allowed"
                )));
            }
        }
        map.remove("approvals");
        map.remove("tools");
        map.remove("models");
        map.remove("hooks");
        map.extend(doc.to_config_entries());
        let yaml = if map.is_empty() {
            String::new()
        } else {
            serde_saphyr::to_string(&Value::Object(map))
                .map_err(|_| RegistryError::Invalid("cannot write config.yaml".into()))?
        };
        write_atomic(&dir.join(PROFILE_CONFIG_FILE), &yaml)?;
        Ok(())
    }

    /// Copie la surcharge de `from` vers `to` (clone d'un bot : un clone d'un bot restreint reste
    /// restreint). Rien à copier : sans effet.
    pub fn copy_policy(&self, from: &str, to: &str, global: &Config) -> Result<(), RegistryError> {
        let doc = self
            .policy_doc(from)
            .map_err(|e| RegistryError::Invalid(e.to_string()))?;
        match doc {
            Some(d) => self.set_policy(to, Some(&d), global),
            None => Ok(()),
        }
    }

    /// Le texte du `config.yaml` d'un profil ; `None` s'il n'existe pas ou est vide. Tout fichier
    /// présent mais illisible, trop gros ou qui n'est pas un fichier ordinaire est une erreur.
    fn config_text(dir: &Path) -> Result<Option<String>, PolicyError> {
        let path = dir.join(PROFILE_CONFIG_FILE);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            return Ok(None);
        };
        if !meta.is_file() {
            return Err(PolicyError(
                "profile config.yaml is not a regular file".into(),
            ));
        }
        if meta.len() > MAX_CONFIG_BYTES {
            return Err(PolicyError("profile config.yaml is too large".into()));
        }
        let text = fs::read_to_string(&path)
            .map_err(|_| PolicyError("profile config.yaml cannot be read".into()))?;
        Ok((!text.trim().is_empty()).then_some(text))
    }

    /// Le `config.yaml` d'un profil comme table, pour le réécrire en gardant ses autres clés.
    fn config_map(dir: &Path) -> Result<serde_json::Map<String, Value>, PolicyError> {
        let Some(text) = Self::config_text(dir)? else {
            return Ok(serde_json::Map::new());
        };
        match serde_saphyr::from_str::<Value>(&text) {
            Ok(Value::Object(m)) => Ok(m),
            Ok(Value::Null) => Ok(serde_json::Map::new()),
            Ok(_) => Err(PolicyError("profile config.yaml is not a mapping".into())),
            Err(_) => Err(PolicyError("profile config.yaml is not valid YAML".into())),
        }
    }

    /// Fusionne `incoming` clé par clé dans `ui_meta` (`null` supprime la clé). `expected` : comparaison-
    /// échange par clé, la moindre divergence refuse toute l'écriture ; les révisions survivent à la
    /// suppression (un client périmé ne peut pas recréer une clé retirée). 64 Kio au plus.
    pub fn configure_ui_meta(
        &self,
        name: &str,
        incoming: &serde_json::Map<String, Value>,
        expected: Option<&Value>,
    ) -> Result<UiMetaOutcome, RegistryError> {
        let (_, dir) = self.existing_dir(name)?;
        if serde_json::to_string(incoming).map_or(true, |s| s.len() > MAX_UI_META_BYTES) {
            return Err(RegistryError::Invalid("ui_meta is too large".into()));
        }
        let expected = match expected {
            None | Some(Value::Null) => None,
            Some(Value::Object(m)) => Some(m),
            Some(_) => {
                return Err(RegistryError::Invalid(
                    "ui_meta_expected_revisions must be an object".into(),
                ))
            }
        };
        static UI_META_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = UI_META_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let mut doc = Self::meta_doc(&dir);
        let mut revisions: std::collections::BTreeMap<String, u64> =
            match doc.get("_ui_meta_revisions") {
                Some(Value::Object(m)) => m
                    .iter()
                    .filter_map(|(k, v)| v.as_u64().map(|n| (k.clone(), n)))
                    .collect(),
                _ => Default::default(),
            };
        let mut conflicts = std::collections::BTreeMap::new();
        if let Some(expected) = expected {
            for key in incoming.keys() {
                let actual = revisions.get(key).copied().unwrap_or(0);
                let wanted = expected.get(key).and_then(Value::as_u64);
                if wanted != Some(actual) {
                    conflicts.insert(key.clone(), (wanted, actual));
                }
            }
        }
        if !conflicts.is_empty() {
            return Ok(UiMetaOutcome {
                applied: false,
                revisions: incoming
                    .keys()
                    .map(|k| (k.clone(), revisions.get(k).copied().unwrap_or(0)))
                    .collect(),
                conflicts,
            });
        }
        let mut current = match doc.get("ui_meta") {
            Some(Value::Object(m)) => m.clone(),
            _ => serde_json::Map::new(),
        };
        for (key, value) in incoming {
            if value.is_null() {
                current.remove(key);
            } else {
                current.insert(key.clone(), value.clone());
            }
            *revisions.entry(key.clone()).or_insert(0) += 1;
        }
        if current.is_empty() {
            doc.remove("ui_meta");
        } else {
            doc.insert("ui_meta".into(), Value::Object(current));
        }
        doc.insert(
            "_ui_meta_revisions".into(),
            Value::Object(
                revisions
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::from(*v)))
                    .collect(),
            ),
        );
        Self::write_meta_doc(&dir, &doc)?;
        Ok(UiMetaOutcome {
            applied: true,
            revisions: incoming.keys().map(|k| (k.clone(), revisions[k])).collect(),
            conflicts: Default::default(),
        })
    }

    // --- avatar ---------------------------------------------------------------------------------

    fn avatar_path(dir: &Path, ext: &str) -> PathBuf {
        dir.join("assets").join(format!("avatar.{ext}"))
    }

    /// L'avatar : `(type MIME, octets)`, ou `None`.
    pub fn avatar(&self, name: &str) -> Option<(&'static str, Vec<u8>)> {
        let (_, dir) = self.existing_dir(name).ok()?;
        AVATAR_TYPES.iter().find_map(|(ext, mime, _)| {
            let p = Self::avatar_path(&dir, ext);
            is_real_file(&p)
                .then(|| fs::read(&p).ok())
                .flatten()
                .map(|b| (*mime, b))
        })
    }

    pub fn has_avatar(&self, name: &str) -> bool {
        let Ok((_, dir)) = self.existing_dir(name) else {
            return false;
        };
        AVATAR_TYPES
            .iter()
            .any(|(ext, _, _)| is_real_file(&Self::avatar_path(&dir, ext)))
    }

    /// Enregistre l'avatar (PNG, JPEG ou WebP reconnu à ses premiers octets, 2 Mo au plus) ; un seul
    /// fichier par profil. Rend sa taille.
    pub fn set_avatar(&self, name: &str, blob: &[u8]) -> Result<usize, RegistryError> {
        let (_, dir) = self.existing_dir(name)?;
        if blob.len() > MAX_ASSET_BYTES {
            return Err(RegistryError::Invalid(format!(
                "asset too large ({} bytes; max 2MB)",
                blob.len()
            )));
        }
        let Some((ext, _, _)) = AVATAR_TYPES.iter().find(|(_, _, sniff)| sniff(blob)) else {
            return Err(RegistryError::Invalid(
                "unsupported image format (PNG/JPEG/WebP only)".into(),
            ));
        };
        let assets = dir.join("assets");
        if !is_real_dir(&assets) {
            crate::create_private_dir_all(&assets)?;
        }
        self.clear_avatar(name)?;
        write_atomic_bytes(&Self::avatar_path(&dir, ext), blob)?;
        Ok(blob.len())
    }

    /// Retire l'avatar. Rend vrai s'il y en avait un.
    pub fn clear_avatar(&self, name: &str) -> Result<bool, RegistryError> {
        let (_, dir) = self.existing_dir(name)?;
        let mut removed = false;
        for (ext, _, _) in AVATAR_TYPES {
            let p = Self::avatar_path(&dir, ext);
            if is_real_file(&p) {
                fs::remove_file(&p)?;
                removed = true;
            }
        }
        Ok(removed)
    }

    fn pixel_path(dir: &Path) -> PathBuf {
        dir.join("assets").join("pixel-avatar.json")
    }

    /// Le personnage en pixel art de l'agent (`{partie: choix}`, des textes courts), s'il en a choisi un.
    pub fn pixel_avatar(&self, name: &str) -> Option<Value> {
        let (_, dir) = self.existing_dir(name).ok()?;
        let p = Self::pixel_path(&dir);
        if !is_real_file(&p) {
            return None;
        }
        let v: Value = serde_json::from_str(&read_text(&p)?).ok()?;
        valid_pixel_avatar(&v).then_some(v)
    }

    /// Enregistre (ou, avec `None`, retire) le personnage. Au plus 12 parties, chacune un mot `[a-z_]{1,24}` :
    /// l'interface ne retient que les choix qu'elle connaît.
    pub fn set_pixel_avatar(&self, name: &str, spec: Option<&Value>) -> Result<(), RegistryError> {
        let (_, dir) = self.existing_dir(name)?;
        let path = Self::pixel_path(&dir);
        let Some(spec) = spec else {
            if is_real_file(&path) {
                fs::remove_file(&path)?;
            }
            return Ok(());
        };
        if !valid_pixel_avatar(spec) {
            return Err(RegistryError::Invalid(
                "avatar must be an object of short lowercase words".into(),
            ));
        }
        let assets = dir.join("assets");
        if !is_real_dir(&assets) {
            crate::create_private_dir_all(&assets)?;
        }
        write_atomic(&path, &spec.to_string())?;
        Ok(())
    }

    /// Supprime le dossier d'un profil. Le profil `default` est protégé. Les sessions
    /// du profil sont l'affaire de l'appelant (voir `Store::count_profile_sessions`).
    pub fn delete(&self, name: &str) -> Result<(), RegistryError> {
        let name = canonical_profile_name(name)?;
        if name == DEFAULT_PROFILE {
            return Err(RegistryError::DefaultProtected);
        }
        let dir = self.dir(&name);
        if !is_real_dir(&dir) {
            return Err(RegistryError::NotFound(name));
        }
        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}

/// `default_model` et avertissements d'une `config.yaml` de profil.
pub fn parse_profile_config(yaml: &str) -> (Option<String>, Vec<String>) {
    let mut warnings = Vec::new();
    if yaml.trim().is_empty() {
        return (None, warnings);
    }
    let root: Value = match serde_saphyr::from_str(yaml) {
        Ok(v) => v,
        Err(e) => {
            warnings.push(format!("config.yaml unreadable: {e}"));
            return (None, warnings);
        }
    };
    let Value::Object(map) = root else {
        if !root.is_null() {
            warnings.push("config.yaml is not a mapping; ignored".into());
        }
        return (None, warnings);
    };
    // `approvals` et `tools` : la surcharge de politique, lue et validée à part
    // ([`crate::profile_policy`]) ; toute autre clé n'est pas prise en compte.
    for key in map.keys().filter(|k| {
        !matches!(
            k.as_str(),
            "default_model" | "approvals" | "tools" | "models" | "hooks"
        )
    }) {
        warnings.push(format!("unsupported option in profile config.yaml: {key}"));
    }
    let model = match map.get("default_model") {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Some(Value::Null) | None => None,
        Some(_) => {
            warnings.push("default_model must be a string; ignored".into());
            None
        }
    };
    (model, warnings)
}

/// Résultat d'une écriture de `ui_meta`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiMetaOutcome {
    pub applied: bool,
    /// Révision de chaque clé écrite (ou, en cas de conflit, sa révision actuelle).
    pub revisions: std::collections::BTreeMap<String, u64>,
    /// Par clé : `(révision attendue, révision actuelle)`.
    pub conflicts: std::collections::BTreeMap<String, (Option<u64>, u64)>,
}

pub const MAX_UI_META_BYTES: usize = 64 * 1024;
/// Taille maximale d'un avatar.
pub const MAX_ASSET_BYTES: usize = 2_000_000;

type Sniff = fn(&[u8]) -> bool;

/// Formats d'avatar : extension, type MIME, reconnaissance par les premiers octets.
const AVATAR_TYPES: &[(&str, &str, Sniff)] = &[
    ("png", "image/png", |b| {
        b.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a])
    }),
    ("jpg", "image/jpeg", |b| b.starts_with(&[0xff, 0xd8, 0xff])),
    ("webp", "image/webp", |b| {
        b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP"
    }),
];

fn valid_pixel_avatar(v: &Value) -> bool {
    let Value::Object(m) = v else { return false };
    !m.is_empty()
        && m.len() <= 12
        && m.iter().all(|(k, v)| {
            let word = |t: &str| {
                (1..=24).contains(&t.len())
                    && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            };
            word(k) && v.as_str().is_some_and(word)
        })
}

fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    write_atomic_bytes(path, text.as_bytes())
}

/// Écrit dans un fichier temporaire voisin puis renomme : un lecteur ne voit jamais un fichier tronqué.
fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(
        ".{name}.tmp{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let result = (|| {
        let mut f = o.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        crate::config::sync_dir(path.parent().unwrap_or_else(|| Path::new(".")))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn yaml_scalar(s: &str) -> String {
    // JSON est du YAML valide : guillemets et échappements corrects pour tout texte.
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn is_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

fn is_real_file(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
}

fn read_text(p: &Path) -> Option<String> {
    if !is_real_file(p) {
        return None;
    }
    let bytes = fs::read(p).ok()?;
    let bytes = &bytes[..bytes.len().min(MAX_SOUL_BYTES)];
    Some(String::from_utf8_lossy(bytes).into_owned())
}

fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()
}
