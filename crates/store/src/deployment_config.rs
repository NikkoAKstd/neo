//! Mode de déploiement (`deployment.mode` : `personal` ou `enterprise`) et les réglages qui en dépendent :
//! métriques Prometheus (`metrics`), journal d'audit (`audit`), copies de la base (`db_backup`), durée de
//! conservation des conversations (`retention`) et réglages propres à l'entreprise (`enterprise`).
//!
//! Le mode ne fait que changer des **valeurs par défaut** et rendre **obligatoires** quelques garde-fous :
//!
//! | | `personal` (défaut) | `enterprise` |
//! |---|---|---|
//! | métriques `/metrics` | désactivées (opt-in) | actives |
//! | journal d'audit | actif, désactivable | toujours actif |
//! | sessions de chaque login | toutes visibles (un seul opérateur) | chacun voit les siennes (admins : toutes) |
//! | rôles par groupes de l'IdP | non | oui (`enterprise.group_roles`) |
//! | limite de requêtes et budgets par login | non | oui |
//!
//! Tout est au plancher de config : l'outil `config` de l'agent n'y touche jamais.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::{login_matches, ConfigError, Role};

/// `deployment.mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeploymentMode {
    /// Un opérateur (et quelques proches de confiance) : rien ne contraint l'usage individuel.
    #[default]
    Personal,
    /// Une organisation : cloisonnement par login, rôles par groupes, audit obligatoire.
    #[serde(alias = "corp")]
    Enterprise,
}

impl DeploymentMode {
    pub fn as_str(self) -> &'static str {
        match self {
            DeploymentMode::Personal => "personal",
            DeploymentMode::Enterprise => "enterprise",
        }
    }
    pub fn is_enterprise(self) -> bool {
        self == DeploymentMode::Enterprise
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeploymentSettings {
    pub mode: DeploymentMode,
    /// Hosts that must answer on a private address (`neo doctor --network` fails on a public one):
    /// `name` or `*.domain`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub private_hosts: Vec<String>,
    /// The company's outbound proxy. No `url`: the variables of the environment count, as before.
    pub proxy: ProxySettings,
}

/// `deployment.proxy`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProxySettings {
    /// `http://host:port`.
    pub url: String,
    /// NAME of the variable (`.env`) holding `user:password`. Absent: none.
    pub credentials_env: Option<String>,
    /// Hosts reached directly: a name or `*.domain`.
    pub no_proxy: Vec<String>,
}

// ------------------------------------------------------------------ metrics

/// `metrics` : un point `GET /metrics` au format texte Prometheus.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MetricsSettings {
    /// Absent : actif en `enterprise`, inactif en `personal`.
    pub enabled: Option<bool>,
    /// NOM de la variable (`.env`) d'un jeton exigé en `Authorization: Bearer` pour lire `/metrics`. Absent :
    /// seule l'authentification habituelle (identité du proxy) protège le point.
    pub token_env: Option<String>,
}

impl MetricsSettings {
    pub fn active(&self, mode: DeploymentMode) -> bool {
        self.enabled.unwrap_or(mode.is_enterprise())
    }
    fn validate(&self) -> Result<(), ConfigError> {
        if let Some(t) = &self.token_env {
            if !crate::secrets::valid_secret_name(t) {
                return Err(ConfigError::Invalid(
                    "metrics: token_env must name an environment variable (letters, digits, _)"
                        .into(),
                ));
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ audit

/// `audit` : journal d'audit, dans la base (table `audit_log`, chaînée par empreintes) et, au choix, dans un
/// fichier JSON Lines (pour un SIEM).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuditSettings {
    /// `false` ne vaut qu'en `personal` : en `enterprise` le journal est toujours tenu.
    pub enabled: bool,
    /// Jours de conservation dans la base (0 : pour toujours). En `enterprise`, au moins 30.
    pub retention_days: u32,
    /// Fichier JSON Lines (chemin absolu) qui reçoit aussi chaque entrée, une ligne par événement.
    pub file: Option<PathBuf>,
}

impl Default for AuditSettings {
    fn default() -> Self {
        AuditSettings {
            enabled: true,
            retention_days: 365,
            file: None,
        }
    }
}

impl AuditSettings {
    pub fn active(&self, mode: DeploymentMode) -> bool {
        self.enabled || mode.is_enterprise()
    }
    fn validate(&self, mode: DeploymentMode) -> Result<(), ConfigError> {
        let bad = |m: &str| Err(ConfigError::Invalid(format!("audit: {m}")));
        if self.retention_days > 36_500 {
            return bad("retention_days must be at most 36500");
        }
        if mode.is_enterprise() && self.retention_days != 0 && self.retention_days < 30 {
            return bad("in enterprise mode, retention_days must be 0 (forever) or at least 30");
        }
        if let Some(f) = &self.file {
            if !f.is_absolute() || f.to_string_lossy().contains("..") {
                return bad("file must be an absolute path");
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ db_backup

/// `db_backup` : copie cohérente de la base SQLite (`VACUUM INTO`) toutes les `interval_h` heures, dans
/// `dir` (par défaut `<données>/backups/db`), en gardant les `keep` dernières.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DbBackupSettings {
    pub enabled: bool,
    pub interval_h: u32,
    pub keep: u32,
    pub dir: Option<PathBuf>,
}

impl Default for DbBackupSettings {
    fn default() -> Self {
        DbBackupSettings {
            enabled: false,
            interval_h: 24,
            keep: 7,
            dir: None,
        }
    }
}

impl DbBackupSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: &str| Err(ConfigError::Invalid(format!("db_backup: {m}")));
        if !(1..=720).contains(&self.interval_h) {
            return bad("interval_h must be 1..=720");
        }
        if !(1..=365).contains(&self.keep) {
            return bad("keep must be 1..=365");
        }
        if let Some(d) = &self.dir {
            if !d.is_absolute() || d.to_string_lossy().contains("..") {
                return bad("dir must be an absolute path");
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ retention

/// An entry of `retention.hold` that names one conversation rather than a person.
pub const HELD_CONVERSATION: &str = "conversation:";

/// `retention` : supprime les conversations inactives depuis `sessions_days` jours (0 : jamais). Les sessions
/// épinglées ne sont supprimées que si `pinned_days` le dit.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetentionSettings {
    pub sessions_days: u32,
    /// Durée des conversations épinglées, en jours (0 : l'épingle garde pour toujours).
    pub pinned_days: u32,
    /// Volume des images envoyées à partir duquel les administrateurs sont prévenus, en Mio (absent : 5120).
    /// Aucune image montrée n'est supprimée pour autant.
    pub images_warn_mb: Option<u32>,
    /// Logins sous séquestre : rien de leurs conversations n'est supprimé, ni par la durée, ni à la demande.
    pub hold: Vec<String>,
    /// Whether a person under a hold is told so, in *My usage*.
    pub hold_told: bool,
    /// Durée propre aux conversations d'un agent, en jours, à la place de `sessions_days`.
    pub agents: std::collections::BTreeMap<String, u32>,
    /// Idle days of the conversations opened by scheduled tasks, in place of the other durations (0: none of their own).
    pub scheduled_days: u32,
}

impl RetentionSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        if self.sessions_days != 0 && !(7..=36_500).contains(&self.sessions_days) {
            return Err(ConfigError::Invalid(
                "retention: sessions_days must be 0 (keep) or 7..=36500".into(),
            ));
        }
        // A pin never shortens: it keeps at least as long as the others.
        if self.pinned_days != 0
            && (self.sessions_days == 0
                || !(self.sessions_days..=36_500).contains(&self.pinned_days))
        {
            return Err(ConfigError::Invalid(
                "retention: pinned_days must be 0 (keep) or sessions_days..=36500, with sessions_days set"
                    .into(),
            ));
        }
        if self.scheduled_days != 0 && !(7..=36_500).contains(&self.scheduled_days) {
            return Err(ConfigError::Invalid(
                "retention: scheduled_days must be 0 (as the others) or 7..=36500".into(),
            ));
        }
        if self.agents.values().any(|d| !(7..=36_500).contains(d)) {
            return Err(ConfigError::Invalid(
                "retention: agents durations must be 7..=36500".into(),
            ));
        }
        if self
            .hold
            .iter()
            .any(|w| w.is_empty() || w.len() > 256 || w.chars().any(char::is_control))
        {
            return Err(ConfigError::Invalid(
                "retention: hold entries are logins, or conversation:<id>".into(),
            ));
        }
        Ok(())
    }

    /// Whether any conversation is ever deleted by a duration.
    pub fn deletes(&self) -> bool {
        self.sessions_days > 0 || self.scheduled_days > 0 || !self.agents.is_empty()
    }

    /// Whether the conversations of `login` are under a hold.
    pub fn held(&self, login: &str) -> bool {
        self.hold.iter().any(|h| h.eq_ignore_ascii_case(login))
    }

    /// The conversations under a hold of their own.
    pub fn held_conversations(&self) -> impl Iterator<Item = &str> {
        self.hold
            .iter()
            .filter_map(|h| h.strip_prefix(HELD_CONVERSATION))
    }
}

// ------------------------------------------------------------------ enterprise

/// Rôles donnés par les groupes de l'IdP (en-tête `enterprise.groups_header`). Le rôle le plus strict gagne,
/// comme pour `auth.readers` / `auth.operators`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GroupRoles {
    pub admins: Vec<String>,
    pub operators: Vec<String>,
    pub readers: Vec<String>,
}

/// `enterprise` : ce qui ne s'applique qu'en `deployment.mode: enterprise`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EnterpriseSettings {
    /// En-tête (posé par le proxy d'authentification, lu seulement en loopback) qui porte les groupes du login,
    /// séparés par des virgules. oauth2-proxy : `x-forwarded-groups`.
    pub groups_header: Option<String>,
    pub group_roles: GroupRoles,
    /// Administrateurs déclarés par login (même syntaxe que `allowed_logins`), sans passer par un groupe :
    /// pour démarrer, ou sans IdP qui transmet les groupes.
    pub admins: Vec<String>,
    /// Un login sans groupe reconnu : `admin`, `operator` ou `reader`. Défaut : `operator` (un administrateur se
    /// déclare, il ne se devine pas).
    pub default_role: String,
    /// Chaque login ne voit que ses sessions (les administrateurs voient tout). Défaut : oui.
    pub session_isolation: bool,
    /// Requêtes REST et WebSocket par minute et par login (0 : sans limite).
    pub rate_limit_per_min: u32,
    /// Jetons (entrée + sortie) par jour UTC et par login (0 : sans limite).
    pub user_daily_tokens: u64,
    /// Dollars par jour UTC et par login (0 : sans limite).
    pub user_daily_usd: f64,
    /// Tokens per calendar month (UTC) and login (0: no limit).
    pub user_monthly_tokens: u64,
    /// Dollars per calendar month (UTC) and login (0: no limit).
    pub user_monthly_usd: f64,
    /// Plafonds propres à certains logins (même syntaxe que `allowed_logins`).
    pub user_limits: BTreeMap<String, UserLimit>,
    /// Limits of the people of a group of the identity provider. Someone in several gets the highest of each.
    pub group_limits: BTreeMap<String, UserLimit>,
    /// Who may use an agent, by its name: logins, `*@domain` and `group:<name>`. An agent with no entry is
    /// open to everyone; an empty list, to administrators only.
    pub agent_access: BTreeMap<String, Vec<String>>,
    /// Who may use Code mode, like `agent_access`. Not set: everyone; an empty list, administrators only.
    pub code_access: Option<Vec<String>>,
    /// Who may make sharing links, as `code_access`. Not set: everyone.
    pub share_access: Option<Vec<String>>,
    /// Who may create and use keys of the OpenAI-compatible API: logins, `*@domain` or `group:<name>`.
    /// Not set: everyone.
    pub api_key_access: Option<Vec<String>>,
    /// Who may talk to neo from Slack and Teams, as `code_access`. Not set: everyone.
    pub chat_access: Option<Vec<String>>,
    /// Who may have the agent control a computer (the isolated desktop or their own), as `code_access`.
    /// Not set: everyone.
    pub computer_access: Option<Vec<String>>,
    /// Who may have Matrix mode and workflows run for them, as `code_access`. Not set: everyone.
    pub workflow_access: Option<Vec<String>>,
    /// Who may use Group Chat rooms, as `code_access`. Not set: everyone.
    pub room_access: Option<Vec<String>>,
    /// Who may use the Kanban board (#166), as `cron_access`. Not set: everyone.
    pub kanban_access: Option<Vec<String>>,
    /// Who may use scheduled tasks (#166): logins, `*@domain` and `group:<name>`. Not set: everyone.
    pub cron_access: Option<Vec<String>>,
    /// Who may use Oracle (#166): logins, `*@domain` and `group:<name>`. Not set: everyone.
    pub oracle_access: Option<Vec<String>>,
    /// Who may use the server's token on GitHub and GitLab in Code mode, as `code_access`. Not set: everyone.
    pub shared_token_access: Option<Vec<String>>,
    /// The agent a new conversation starts with, by group of the identity provider, when the person picks none.
    /// Someone in several of these groups gets the first by group name whose agent they may use.
    pub group_agents: BTreeMap<String, String>,
    /// Answers one person may have running at once, by group of the identity provider (0: no limit). In several
    /// of these groups, the highest applies; in none, `tools.max_turns_per_person`.
    pub group_turns: BTreeMap<String, usize>,
    /// A word from the company, in plain text with links, shown to everyone in *Help* with `auth.contact`.
    pub company_message: Option<String>,
    /// Provisionnement SCIM 2.0 par l'IdP (`/scim/v2`).
    pub scim: ScimSettings,
}

/// `enterprise.scim` : l'IdP (Okta, Entra ID…) crée, désactive et range dans des groupes les logins par
/// SCIM 2.0, sur `/scim/v2/Users` et `/scim/v2/Groups`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScimSettings {
    pub enabled: bool,
    /// NOM de la variable (`.env`) du jeton que l'IdP envoie en `Authorization: Bearer`. Obligatoire.
    pub token_env: Option<String>,
    /// Seuls les logins provisionnés (et actifs) par SCIM sont admis ; les logins de `enterprise.admins`
    /// le sont toujours (pour ne jamais s'enfermer dehors).
    pub require_provisioned: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UserLimit {
    pub daily_tokens: Option<u64>,
    pub daily_usd: Option<f64>,
    pub monthly_tokens: Option<u64>,
    pub monthly_usd: Option<f64>,
}

impl Eq for UserLimit {}

impl Default for EnterpriseSettings {
    fn default() -> Self {
        EnterpriseSettings {
            groups_header: None,
            group_roles: GroupRoles::default(),
            admins: Vec::new(),
            default_role: "operator".into(),
            session_isolation: true,
            rate_limit_per_min: 0,
            user_daily_tokens: 0,
            user_daily_usd: 0.0,
            user_monthly_tokens: 0,
            user_monthly_usd: 0.0,
            user_limits: BTreeMap::new(),
            group_limits: BTreeMap::new(),
            agent_access: BTreeMap::new(),
            code_access: None,
            share_access: None,
            api_key_access: None,
            chat_access: None,
            computer_access: None,
            workflow_access: None,
            room_access: None,
            cron_access: None,
            kanban_access: None,
            oracle_access: None,
            shared_token_access: None,
            group_agents: BTreeMap::new(),
            group_turns: BTreeMap::new(),
            company_message: None,
            scim: ScimSettings::default(),
        }
    }
}

impl Eq for EnterpriseSettings {}

pub fn parse_role(s: &str) -> Option<Role> {
    match s {
        "admin" => Some(Role::Admin),
        "operator" => Some(Role::Operator),
        "reader" => Some(Role::Reader),
        _ => None,
    }
}

impl EnterpriseSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: &str| Err(ConfigError::Invalid(format!("enterprise: {m}")));
        if let Some(h) = &self.groups_header {
            if h.is_empty()
                || h.len() > 64
                || !h
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return bad("groups_header must be an HTTP header name");
            }
        }
        if parse_role(&self.default_role).is_none() {
            return bad("default_role must be admin, operator or reader");
        }
        if self.admins.iter().any(|a| a.is_empty() || a.len() > 256) {
            return bad("admins must be logins or *@domain");
        }
        let g = &self.group_roles;
        for name in g.admins.iter().chain(&g.operators).chain(&g.readers) {
            if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
                return bad("group names must be 1..=256 printable characters");
            }
        }
        if !self.user_daily_usd.is_finite() || self.user_daily_usd < 0.0 {
            return bad("user_daily_usd must be a positive number");
        }
        if self.scim.enabled {
            match &self.scim.token_env {
                Some(t) if crate::secrets::valid_secret_name(t) => {}
                _ => {
                    return bad(
                        "scim.enabled needs scim.token_env (the NAME of an environment variable)",
                    )
                }
            }
        } else if self.scim.require_provisioned {
            return bad("scim.require_provisioned needs scim.enabled");
        }
        if !self.user_monthly_usd.is_finite() || self.user_monthly_usd < 0.0 {
            return bad("user_monthly_usd must be a positive number");
        }
        for (k, l) in self.user_limits.iter().chain(&self.group_limits) {
            if k.is_empty() || k.len() > 256 {
                return bad("user_limits and group_limits need a login, *@domain or group as key");
            }
            if [l.daily_usd, l.monthly_usd]
                .iter()
                .any(|v| v.is_some_and(|v| !v.is_finite() || v < 0.0))
            {
                return bad("user_limits and group_limits: dollars must be a positive number");
            }
        }
        for (agent, who) in &self.agent_access {
            if agent.is_empty() || agent.len() > 64 {
                return bad("agent_access keys must be agent names");
            }
            if who.iter().any(|w| {
                let w = w.strip_prefix("group:").unwrap_or(w);
                w.is_empty() || w.len() > 256 || w.chars().any(char::is_control)
            }) {
                return bad("agent_access entries are logins, *@domain or group:<name>");
            }
        }
        if self.code_access.iter().flatten().any(|w| {
            let w = w.strip_prefix("group:").unwrap_or(w);
            w.is_empty() || w.len() > 256 || w.chars().any(char::is_control)
        }) {
            return bad("code_access entries are logins, *@domain or group:<name>");
        }
        if self.shared_token_access.iter().flatten().any(|w| {
            w.is_empty()
                || w.len() > 256
                || w.chars().any(char::is_control)
                || w.trim_start_matches("group:").is_empty()
        }) {
            return bad("shared_token_access entries are logins, *@domain or group:<name>");
        }
        if self.share_access.iter().flatten().any(|w| {
            let w = w.strip_prefix("group:").unwrap_or(w);
            w.is_empty() || w.len() > 256 || w.chars().any(char::is_control)
        }) {
            return bad("share_access entries are logins, *@domain or group:<name>");
        }
        if self.api_key_access.iter().flatten().any(|w| {
            let w = w.strip_prefix("group:").unwrap_or(w);
            w.is_empty() || w.len() > 256 || w.chars().any(char::is_control)
        }) {
            return bad("api_key_access entries are logins, *@domain or group:<name>");
        }
        if self.chat_access.iter().flatten().any(|w| {
            let w = w.strip_prefix("group:").unwrap_or(w);
            w.is_empty() || w.len() > 256 || w.chars().any(char::is_control)
        }) {
            return bad("chat_access entries are logins, *@domain or group:<name>");
        }
        if self.computer_access.iter().flatten().any(|w| {
            let w = w.strip_prefix("group:").unwrap_or(w);
            w.is_empty() || w.len() > 256 || w.chars().any(char::is_control)
        }) {
            return bad("computer_access entries are logins, *@domain or group:<name>");
        }
        if self.workflow_access.iter().flatten().any(|w| {
            let w = w.strip_prefix("group:").unwrap_or(w);
            w.is_empty() || w.len() > 256 || w.chars().any(char::is_control)
        }) {
            return bad("workflow_access entries are logins, *@domain or group:<name>");
        }
        if self.room_access.iter().flatten().any(|w| {
            let w = w.strip_prefix("group:").unwrap_or(w);
            w.is_empty() || w.len() > 256 || w.chars().any(char::is_control)
        }) {
            return bad("room_access entries are logins, *@domain or group:<name>");
        }
        if self.kanban_access.iter().flatten().any(|w| {
            let w = w.strip_prefix("group:").unwrap_or(w);
            w.is_empty() || w.len() > 256 || w.chars().any(char::is_control)
        }) {
            return bad("kanban_access entries are logins, *@domain or group:<name>");
        }
        if self.cron_access.iter().flatten().any(|w| {
            let w = w.strip_prefix("group:").unwrap_or(w);
            w.is_empty() || w.len() > 256 || w.chars().any(char::is_control)
        }) {
            return bad("cron_access entries are logins, *@domain or group:<name>");
        }
        if self.oracle_access.iter().flatten().any(|w| {
            let w = w.strip_prefix("group:").unwrap_or(w);
            w.is_empty() || w.len() > 256 || w.chars().any(char::is_control)
        }) {
            return bad("oracle_access entries are logins, *@domain or group:<name>");
        }
        Ok(())
    }

    /// Whether `login`, a member of `groups`, may use `agent`. Administrators always may.
    pub fn agent_open(&self, agent: &str, login: &str, groups: &[String]) -> bool {
        self.agent_access
            .get(agent)
            .is_none_or(|list| self.listed(list, login, groups))
    }

    /// Whether `login`, a member of `groups`, may use Code mode. Administrators always may.
    pub fn code_open(&self, login: &str, groups: &[String]) -> bool {
        self.code_access
            .as_ref()
            .is_none_or(|list| self.listed(list, login, groups))
    }

    /// Whether `login`, a member of `groups`, may use the server's token. Administrators always may.
    pub fn shared_token_open(&self, login: &str, groups: &[String]) -> bool {
        self.shared_token_access
            .as_ref()
            .is_none_or(|list| self.listed(list, login, groups))
    }

    /// Whether `login`, a member of `groups`, may make sharing links. Administrators always may.
    pub fn share_open(&self, login: &str, groups: &[String]) -> bool {
        self.share_access
            .as_ref()
            .is_none_or(|list| self.listed(list, login, groups))
    }

    /// Whether `login` may hold a key of the API (`api_key_access`).
    pub fn api_key_open(&self, login: &str, groups: &[String]) -> bool {
        self.api_key_access
            .as_ref()
            .is_none_or(|list| self.listed(list, login, groups))
    }

    /// Whether `login` may run Matrix mode and workflows (`workflow_access`).
    pub fn workflow_open(&self, login: &str, groups: &[String]) -> bool {
        self.workflow_access
            .as_ref()
            .is_none_or(|list| self.listed(list, login, groups))
    }

    /// Whether `login` may use Group Chat rooms (`room_access`).
    pub fn room_open(&self, login: &str, groups: &[String]) -> bool {
        self.room_access
            .as_ref()
            .is_none_or(|list| self.listed(list, login, groups))
    }

    /// Whether `login` may use the Kanban board (`kanban_access`).
    pub fn kanban_open(&self, login: &str, groups: &[String]) -> bool {
        self.kanban_access
            .as_ref()
            .is_none_or(|list| self.listed(list, login, groups))
    }

    /// Whether `login` may use scheduled tasks (`cron_access`).
    pub fn cron_open(&self, login: &str, groups: &[String]) -> bool {
        self.cron_access
            .as_ref()
            .is_none_or(|list| self.listed(list, login, groups))
    }

    /// Whether `login` may use Oracle (`oracle_access`).
    pub fn oracle_open(&self, login: &str, groups: &[String]) -> bool {
        self.oracle_access
            .as_ref()
            .is_none_or(|list| self.listed(list, login, groups))
    }

    /// Whether `login` may have a computer controlled (`computer_access`).
    pub fn computer_open(&self, login: &str, groups: &[String]) -> bool {
        self.computer_access
            .as_ref()
            .is_none_or(|list| self.listed(list, login, groups))
    }

    /// Whether `login` may use neo from Slack and Teams (`chat_access`).
    pub fn chat_open(&self, login: &str, groups: &[String]) -> bool {
        self.chat_access
            .as_ref()
            .is_none_or(|list| self.listed(list, login, groups))
    }

    fn listed(&self, list: &[String], login: &str, groups: &[String]) -> bool {
        if self.admins.iter().any(|a| login_matches(a, login))
            || self.role_from_groups(groups) == Role::Admin
        {
            return true;
        }
        Self::on_list(list, login, groups)
    }

    /// The access lists of features that are set, by the name of their setting.
    pub fn feature_lists(&self) -> Vec<(&'static str, &[String])> {
        [
            ("code_access", &self.code_access),
            ("share_access", &self.share_access),
            ("api_key_access", &self.api_key_access),
            ("chat_access", &self.chat_access),
            ("computer_access", &self.computer_access),
            ("workflow_access", &self.workflow_access),
            ("room_access", &self.room_access),
            ("kanban_access", &self.kanban_access),
            ("cron_access", &self.cron_access),
            ("oracle_access", &self.oracle_access),
            ("shared_token_access", &self.shared_token_access),
        ]
        .into_iter()
        .filter_map(|(name, list)| Some((name, list.as_deref()?)))
        .collect()
    }

    /// Whether `list` itself names `login`, whatever their role.
    pub fn on_list(list: &[String], login: &str, groups: &[String]) -> bool {
        list.iter().any(|w| match w.strip_prefix("group:") {
            Some(g) => groups.iter().any(|m| m.eq_ignore_ascii_case(g)),
            None => login_matches(w, login),
        })
    }

    /// Le rôle donné par les groupes : le plus strict des groupes reconnus ; sans groupe reconnu,
    /// `default_role`.
    pub fn role_from_groups(&self, groups: &[String]) -> Role {
        let has = |list: &[String]| {
            groups
                .iter()
                .any(|g| list.iter().any(|e| e.eq_ignore_ascii_case(g)))
        };
        let g = &self.group_roles;
        if has(&g.readers) {
            Role::Reader
        } else if has(&g.operators) {
            Role::Operator
        } else if has(&g.admins) {
            Role::Admin
        } else {
            parse_role(&self.default_role).unwrap_or(Role::Operator)
        }
    }

    /// The limits of `login`, a member of `groups`. The person's own entry and the highest of their groups both
    /// apply (the strictest wins); the defaults apply where neither says anything. 0: no limit.
    pub fn person_limits(&self, login: &str, groups: &[String]) -> PersonLimits {
        // L'entrée exacte l'emporte sur `*@domaine`.
        let mut mine: Vec<_> = self
            .user_limits
            .iter()
            .filter(|(k, _)| login_matches(k, login))
            .collect();
        mine.sort_by_key(|(k, _)| !k.starts_with("*@"));
        let own =
            |f: fn(&UserLimit) -> Option<f64>| mine.iter().filter_map(|(_, l)| f(l)).next_back();
        let theirs = |f: fn(&UserLimit) -> Option<f64>| {
            self.group_limits
                .iter()
                .filter(|(g, _)| groups.iter().any(|m| m.eq_ignore_ascii_case(g)))
                .filter_map(|(g, l)| f(l).map(|v| (g, v)))
                // 0 is "no limit": the highest of all.
                .max_by(|a, b| {
                    let rank = |v: f64| if v == 0.0 { f64::INFINITY } else { v };
                    rank(a.1).total_cmp(&rank(b.1))
                })
        };
        let pick = |f: fn(&UserLimit) -> Option<f64>, default: f64| {
            let (mine, group) = (own(f), theirs(f));
            if mine.is_none() && group.is_none() {
                return Limit {
                    max: default,
                    group: None,
                };
            }
            let real = |v: Option<f64>| v.filter(|v| *v > 0.0);
            match (
                real(mine),
                group.and_then(|(g, v)| real(Some(v)).map(|v| (g, v))),
            ) {
                (Some(m), Some((g, v))) if v < m => Limit {
                    max: v,
                    group: Some(g.clone()),
                },
                (Some(m), _) => Limit {
                    max: m,
                    group: None,
                },
                (None, Some((g, v))) => Limit {
                    max: v,
                    group: Some(g.clone()),
                },
                (None, None) => Limit {
                    max: 0.0,
                    group: None,
                },
            }
        };
        PersonLimits {
            daily_tokens: pick(
                |l| l.daily_tokens.map(|v| v as f64),
                self.user_daily_tokens as f64,
            ),
            daily_usd: pick(|l| l.daily_usd, self.user_daily_usd),
            monthly_tokens: pick(
                |l| l.monthly_tokens.map(|v| v as f64),
                self.user_monthly_tokens as f64,
            ),
            monthly_usd: pick(|l| l.monthly_usd, self.user_monthly_usd),
        }
    }
}

/// One limit of a person: `max` (0: none), and the group it comes from.
#[derive(Debug, Clone, PartialEq)]
pub struct Limit {
    pub max: f64,
    pub group: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PersonLimits {
    pub daily_tokens: Limit,
    pub daily_usd: Limit,
    pub monthly_tokens: Limit,
    pub monthly_usd: Limit,
}

// ------------------------------------------------------------------ database

/// `database` : où vit la base. Par défaut SQLite, `neo.db` dans le dossier de données. Avec
/// `url_env`, PostgreSQL (haute disponibilité : plusieurs serveurs, un seul actif à la fois, voir
/// docs/high-availability.md).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DatabaseSettings {
    /// NOM de la variable (`.env`, environnement) qui tient l'URL `postgres://…` : elle contient un
    /// mot de passe, elle n'est donc jamais écrite dans config.yaml.
    pub url_env: Option<String>,
}

impl DatabaseSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        if let Some(t) = &self.url_env {
            if !crate::secrets::valid_secret_name(t) {
                return Err(ConfigError::Invalid(
                    "database: url_env must name an environment variable (letters, digits, _)"
                        .into(),
                ));
            }
        }
        Ok(())
    }

    /// L'URL PostgreSQL, si la base en est une : `Ok(None)` pour SQLite, une erreur si la variable
    /// nommée manque.
    pub fn postgres_url(&self, home: &std::path::Path) -> Result<Option<String>, ConfigError> {
        let Some(name) = &self.url_env else {
            return Ok(None);
        };
        match crate::config::read_env_secret(home, name).filter(|v| !v.trim().is_empty()) {
            Some(url) => Ok(Some(url)),
            None => Err(ConfigError::Invalid(format!(
                "database.url_env names {name}, which is not set (.env or the environment)"
            ))),
        }
    }
}

/// Valide les sections de ce module (appelé par `Config::validate`).
pub fn validate_all(
    deployment: &DeploymentSettings,
    metrics: &MetricsSettings,
    audit: &AuditSettings,
    db_backup: &DbBackupSettings,
    retention: &RetentionSettings,
    enterprise: &EnterpriseSettings,
    database: &DatabaseSettings,
) -> Result<(), ConfigError> {
    database.validate()?;
    let p = &deployment.proxy;
    if !p.url.is_empty() {
        neo_core::outbound::Outbound::new(&p.url, None, &p.no_proxy)
            .map_err(|e| ConfigError::Invalid(format!("deployment.proxy: {e}")))?;
    }
    metrics.validate()?;
    audit.validate(deployment.mode)?;
    db_backup.validate()?;
    retention.validate()?;
    enterprise.validate()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_with_a_list_is_open_to_it_and_to_administrators_only() {
        let mut e = EnterpriseSettings {
            admins: vec!["boss@ex.com".into()],
            ..EnterpriseSettings::default()
        };
        e.agent_access
            .insert("hr".into(), vec!["group:HR".into(), "ann@ex.com".into()]);
        e.agent_access.insert("nobody".into(), Vec::new());
        let hr = vec!["hr".to_owned()];
        assert!(e.agent_open("hr", "ann@ex.com", &[]));
        assert!(e.agent_open("hr", "bob@ex.com", &hr));
        assert!(!e.agent_open("hr", "bob@ex.com", &[]));
        assert!(e.agent_open("hr", "boss@ex.com", &[]));
        assert!(!e.agent_open("nobody", "ann@ex.com", &hr));
        assert!(e.agent_open("other", "bob@ex.com", &[]));
    }

    fn daily(e: &EnterpriseSettings, login: &str) -> (u64, f64) {
        let l = e.person_limits(login, &[]);
        (l.daily_tokens.max as u64, l.daily_usd.max)
    }

    #[test]
    fn the_strictest_of_the_person_and_their_highest_group_applies() {
        let limit = |monthly_usd: f64| UserLimit {
            monthly_usd: Some(monthly_usd),
            ..UserLimit::default()
        };
        let mut e = EnterpriseSettings {
            user_monthly_usd: 10.0,
            ..EnterpriseSettings::default()
        };
        e.group_limits.insert("Dev".into(), limit(50.0));
        e.group_limits.insert("ops".into(), limit(80.0));
        e.user_limits.insert("ann@ex.com".into(), limit(30.0));
        let groups = vec!["dev".to_owned(), "ops".to_owned()];
        let of = |login: &str, groups: &[String]| {
            let l = e.person_limits(login, groups).monthly_usd;
            (l.max, l.group)
        };
        // A group replaces the default, the highest of them.
        assert_eq!(of("bob@ex.com", &groups), (80.0, Some("ops".into())));
        assert_eq!(of("bob@ex.com", &[]), (10.0, None));
        assert_eq!(of("ann@ex.com", &groups), (30.0, None));
        e.group_limits.insert("ops".into(), limit(0.0));
        assert_eq!(e.person_limits("bob@ex.com", &groups).monthly_usd.max, 0.0);
    }

    #[test]
    fn group_roles_strictest_wins() {
        let e = EnterpriseSettings {
            group_roles: GroupRoles {
                admins: vec!["it".into()],
                operators: vec!["staff".into()],
                readers: vec!["audit".into()],
            },
            ..Default::default()
        };
        assert_eq!(e.role_from_groups(&["IT".into()]), Role::Admin);
        assert_eq!(
            e.role_from_groups(&["it".into(), "staff".into()]),
            Role::Operator
        );
        assert_eq!(
            e.role_from_groups(&["audit".into(), "it".into()]),
            Role::Reader
        );
        assert_eq!(e.role_from_groups(&[]), Role::Operator);
    }

    #[test]
    fn exact_user_limit_beats_domain() {
        let mut e = EnterpriseSettings {
            user_daily_tokens: 100,
            ..Default::default()
        };
        e.user_limits.insert(
            "*@ex.com".into(),
            UserLimit {
                daily_tokens: Some(10),
                daily_usd: None,
                monthly_tokens: None,
                monthly_usd: None,
            },
        );
        e.user_limits.insert(
            "bob@ex.com".into(),
            UserLimit {
                daily_tokens: Some(50),
                daily_usd: Some(2.0),
                monthly_tokens: None,
                monthly_usd: None,
            },
        );
        assert_eq!(daily(&e, "bob@ex.com"), (50, 2.0));
        assert_eq!(daily(&e, "eve@ex.com"), (10, 0.0));
        assert_eq!(daily(&e, "x@other"), (100, 0.0));
    }

    #[test]
    fn defaults_depend_on_mode() {
        let m = MetricsSettings::default();
        assert!(!m.active(DeploymentMode::Personal));
        assert!(m.active(DeploymentMode::Enterprise));
        let a = AuditSettings {
            enabled: false,
            ..Default::default()
        };
        assert!(!a.active(DeploymentMode::Personal));
        assert!(a.active(DeploymentMode::Enterprise));
    }

    #[test]
    fn corp_alias() {
        let d: DeploymentSettings = serde_saphyr::from_str("mode: corp").unwrap();
        assert_eq!(d.mode, DeploymentMode::Enterprise);
    }
}

#[cfg(test)]
mod retention_tests {
    use super::*;

    #[test]
    fn a_pin_never_keeps_less_than_no_pin() {
        let ok = |sessions_days, pinned_days| {
            RetentionSettings {
                hold: vec![],
                hold_told: false,
                agents: Default::default(),
                sessions_days,
                pinned_days,
                scheduled_days: 0,
                images_warn_mb: None,
            }
            .validate()
            .is_ok()
        };
        assert!(ok(0, 0) && ok(30, 0) && ok(30, 30) && ok(30, 365));
        assert!(!ok(0, 30) && !ok(30, 29) && !ok(30, 36_501));
    }
}
