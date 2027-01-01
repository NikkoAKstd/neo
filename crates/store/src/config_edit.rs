//! Édition contrôlée de `<home>/config.yaml` (outil d'agent `config`).
//!
//! Un seul chemin d'écriture, et il est étroit :
//! - la clé est en notation pointée (`cron.retention_days`), sans échappement : chaque segment est
//!   `[A-Za-z0-9_-]{1,64}`, ce qui exclut points échappés, crochets, espaces et non-ASCII ;
//! - la clé doit exister dans le schéma de [`Config`] (clés inconnues refusées, y compris sous les
//!   sections dont les structures tolèrent les champs inconnus) ;
//! - le fichier n'est JAMAIS écrit sans qu'on ait relu le texte produit avec le chargeur du serveur
//!   ([`Config::parse_text`] : serde + `validate()`) ;
//! - **plancher non modifiable** : voir [`FLOOR_DOC`]. Il est contrôlé deux fois, sur le chemin
//!   (message net) et sur la DIFFÉRENCE entre l'ancienne et la nouvelle config (aucun contournement
//!   par alias, casse, sous-arbre entier, tableau, ancre YAML ou valeur JSON passée en chaîne) ;
//! - écriture atomique (fichier temporaire + rename, 0600), sauvegarde `config.yaml.bak` de la
//!   version précédente, refus si le fichier a changé entre la lecture et le rename.
//!
//! Le chemin du fichier est celui de `home` : jamais un argument du modèle. Les commentaires du
//! fichier ne sont pas conservés (le YAML est réécrit depuis le document relu) ; la sauvegarde
//! garde la version commentée.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use serde_json::{Map, Value};

use crate::config::is_engine_kind;
use crate::config::{lock_writes, only_secret_refs, write_atomic_unlocked, Config, CONFIG_FILE};
use crate::config::{CliEntry, McpServerEntry, ModelEntry, ProviderEntry};

/// Sauvegarde de la version précédente, à côté du fichier.
pub const BACKUP_FILE: &str = "config.yaml.bak";
/// Taille maximale lue de `config.yaml` (le serveur n'en écrit jamais d'aussi gros).
pub const MAX_CONFIG_BYTES: u64 = 256 * 1024;
/// Taille maximale d'une valeur écrite (sérialisée en JSON) : la carte d'approbation la montre en entier.
pub const MAX_VALUE_BYTES: usize = 8 * 1024;
const MAX_KEY_BYTES: usize = 200;
const MAX_SEGMENTS: usize = 6;
const MAX_SEGMENT_CHARS: usize = 64;
const MAX_STRING_CHARS: usize = 4096;
const MAX_LIST_ITEMS: usize = 64;
const MAX_VALUE_DEPTH: usize = 6;

/// Sections que l'outil ne modifie jamais, quoi qu'approuve l'utilisateur (le fichier se change à
/// la main). Plus : `llm.api_key_env`, `llm.base_url`, `web.search.api_key_env`,
/// `providers.*.api_key_env` et `providers.*.base_url` (voir [`floor_reason`]).
///
/// - `auth`, `server`, `data_dir` : qui peut entrer, où le serveur écoute, où sont ses données ;
/// - `tools` : démon d'outils, liste `always` (approbations permanentes), commandes à identifiants ;
/// - `mcp`, `mcp_servers` : lancement de programmes et d'accès réseau tiers ;
/// - `engines` : où tournent les harnais externes (uid du serveur ou uid dédié) et qui peut s'en servir ;
/// - `approvals` : les règles de sécurité (mode d'approbation, refus, liste blanche, politique des
///   runs sans humain) : l'agent ne les modifie jamais lui-même (upstream : `approval_config_set.py`) ;
/// - `web`, `media` : où partent les recherches (chaîne de fournisseurs, URL d'une instance
///   SearXNG, réseau privé autorisé ou non), quelle clé les signe, et ce que l'agent peut dépenser
///   (images générées par session et par heure) : un choix humain. Avant ce lot, seuls
///   `web.search.api_key_env` et `provider` l'étaient ; `web.search.provider` entre au plancher ;
/// - `computer` : l'écran que voit et manipule l'agent, dont celui de la personne ;
/// - `rooms` (salons de bots) : combien de tours de modèle un message de salon peut lancer (par jour, en
///   même temps, par discussion) : un coût, donc un choix humain ;
/// - `routing`, `fallback` : quel modèle sert quel usage (dont des usages de sécurité
///   comme `approval`) et quand on bascule de l'un à l'autre : un choix de l'administrateur, pas de
///   l'agent. La liste `models.allowed` d'un profil est dans `profiles/<id>/config.yaml`, que l'outil
///   n'atteint pas.
pub const FLOOR_DOC: [&str; 37] = [
    "auth",
    "deployment",
    "database",
    "metrics",
    "audit",
    "db_backup",
    "retention",
    "enterprise",
    "data_levels",
    "update",
    "telemetry",
    "backup",
    "registries",
    "automations",
    "server",
    "data_dir",
    "tools",
    "approvals",
    "mcp",
    "mcp_servers",
    "engines",
    "routing",
    "fallback",
    "vault",
    "security",
    "hooks",
    "web",
    "computer",
    "media",
    "model_ranking",
    "plugins",
    "webhooks",
    "api",
    "chat",
    "semantic",
    "rooms",
    "code",
];

#[derive(Debug, thiserror::Error)]
pub enum EditError {
    /// Clé du plancher : refusée même avec approbation.
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Unknown(String),
    /// Syntaxe de la clé, valeur refusée, ou config qui ne validerait pas.
    #[error("{0}")]
    Invalid(String),
    #[error("config.yaml changed on disk while it was being edited: nothing was written, retry")]
    Conflict,
    #[error("config.yaml could not be read or written ({0})")]
    Io(String),
}

/// Ce que l'on fait d'une clé.
#[derive(Debug, Clone, PartialEq)]
pub enum EditOp {
    Set(Value),
    Unset,
}

/// Quand un changement prend effet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reload {
    /// Appliqué à chaud par le serveur.
    Hot,
    /// Au prochain démarrage du serveur.
    Restart,
}

/// Réglages rechargés à chaud : le dispatcher kanban (sauf l'interrupteur `dispatch`, qui démarre
/// ou non la boucle) et deux réglages de cron (`enabled` démarre le planificateur), et l'affichage de l'interface.
pub fn reload_class(path: &str) -> Reload {
    match path {
        "kanban.dispatch" => Reload::Restart,
        p if p.starts_with("kanban.") => Reload::Hot,
        "cron.approval_timeout_s" | "cron.retention_days" => Reload::Hot,
        // Relu à chaque chargement de l'interface.
        p if p.starts_with("interface.") => Reload::Hot,
        _ => Reload::Restart,
    }
}

// ------------------------------------------------------------------ clé et plancher

/// Découpe une clé en segments. Pas d'échappement des points : un segment contenant autre chose
/// que `[A-Za-z0-9_-]` (point échappé, crochet, espace, Unicode) est refusé.
fn valid_segment(s: &str) -> bool {
    (1..=MAX_SEGMENT_CHARS).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

pub fn parse_key(key: &str) -> Result<Vec<String>, EditError> {
    let bad = |m: &str| Err(EditError::Invalid(format!("invalid key: {m}")));
    if key.is_empty() {
        return bad("empty");
    }
    if key.len() > MAX_KEY_BYTES {
        return bad("too long");
    }
    if key.contains('\\') {
        return bad("escaped dots are not supported; keys are plain dotted paths");
    }
    let segs: Vec<&str> = key.split('.').collect();
    if segs.len() > MAX_SEGMENTS {
        return bad("too deep");
    }
    for s in &segs {
        if s.is_empty() {
            return bad("empty segment (leading, trailing or doubled dot)");
        }
        if !valid_segment(s) {
            return bad("each segment is 1 to 64 characters among A-Z a-z 0-9 _ -");
        }
    }
    Ok(segs.into_iter().map(str::to_owned).collect())
}

/// Pourquoi ce chemin est au plancher (comparaison insensible à la casse), sinon `None`.
/// Un chemin PARENT d'une clé protégée (`llm`, `providers.x`) n'est pas protégé ici : le contrôle
/// sur la différence de config ([`floor_diff`]) refuse tout changement qui toucherait la clé protégée.
pub fn floor_reason(segs: &[String]) -> Option<&'static str> {
    let l: Vec<String> = segs.iter().map(|s| s.to_ascii_lowercase()).collect();
    let l: Vec<&str> = l.iter().map(String::as_str).collect();
    match l.as_slice() {
        ["auth", ..] => Some("access control (who may log in)"),
        ["deployment", ..] => Some("the deployment mode (personal or enterprise)"),
        ["database", ..] => Some("the database (where every conversation is stored, and with which credentials)"),
        ["enterprise", ..] => Some("enterprise settings (roles by group, per-login isolation, limits and budgets)"),
        ["data_levels", ..] => Some("data levels (which data may go to which model)"),
        ["metrics", ..] => Some("the Prometheus metrics endpoint"),
        ["audit", ..] => Some("the audit log (an agent never edits the record of what it did)"),
        ["db_backup", ..] => Some("database backups (where copies of every conversation are written)"),
        ["retention", ..] => Some("how long conversations are kept (deleting them is a human's choice)"),
        ["update", ..] => Some("server updates (what is checked, and whether a new version is installed by itself)"),
        ["backup", ..] => Some("backup (which repository receives a copy of the configuration, with which token)"),
        ["automations", ..] => Some("automation rules (which events launch which scheduled job)"),
        ["registries", ..] => Some("package registries (where MCP servers and tools fetch their packages, with which credentials)"),
        ["telemetry", ..] => Some("telemetry export (where traces are sent, with which headers)"),
        ["budget", ..] => Some("spending limits (an administrator's choice: the agent does not raise its own ceiling)"),
        ["delegation", "worktrees"] => Some("git worktrees of subagents (they write in a repository)"),
        ["delegation", "child_timeout_s"] => Some("how long a subagent may run (a spending choice)"),
        ["delegation", "llm_concurrency"] | ["delegation", "explore_rounds"] => {
            Some("how much subagents may call the model (a spending choice)")
        }
        ["delegation", "fallback"] => Some("reruns of subagents on the stronger model (a spending choice)"),
        ["delegation", "fan_out", ..] => Some("the fan-out (how many subagents one run may launch: a spending choice)"),
        ["code", ..] => Some("the code mode (which GitHub address and which token repositories are cloned and pushed with)"),
        ["server", ..] => Some("where the server listens"),
        ["data_dir", ..] => Some("the data directory"),
        ["tools", ..] => Some(
            "host tools, host folders (tools.roots), the network policy of commands (tools.network), \
             package installation (tools.packages), permanent approvals and credentialed commands",
        ),
        ["engines", ..] => Some(
            "external harnesses (whether they run under their own uid, and which roles may use them)",
        ),
        ["approvals", ..] => Some("approval rules (mode, deny, allowlist, background-run policy)"),
        ["webhooks", ..] => Some(
            "outgoing webhooks (where events are sent, which secret signs them): a human's choice",
        ),
        ["semantic", ..] => Some("the search by meaning (which model reads the text of the documents): a human's choice"),
        ["chat", ..] => Some("Slack and Teams (whether people talk to the agents there, and in which channels): a human's choice"),
        ["api", ..] => Some("the API other programs call (whether it is open, how much they may ask): a human's choice"),
        ["memory", "consolidation", ..] => Some(
            "the periodic memory review (it sends the memory's text to a model)",
        ),
        ["memory", "review_interval"] => Some(
            "how often the agent reviews a conversation to save what is worth remembering (a model call, so a cost: a human's choice)",
        ),
        ["memory", "provider"] | ["memory", "http", ..] => Some(
            "the external memory provider (which service receives conversation text, which key it uses)",
        ),
        ["plugins", ..] => Some(
            "plugins (which are active, whether the app may activate them, where they may be \
             installed from): a plugin brings skills and MCP servers, so only a human activates one",
        ),
        ["skills", "hub", ..] => Some("the skill hub (sources, network access, installation)"),
        ["skills", "bundled", ..] => Some("bundled skills (what the server copies into skills/)"),
        ["skills", "curator", ..] => Some("the skill curator (background review of skills)"),
        ["skills", "agent_manage"] => Some("the agent's right to modify existing skills"),
        ["skills", "agent_create"] | ["skills", "agent_create_approval"] | ["skills", "agent_created_enabled"] | ["skills", "creation_nudge_interval"] => {
            Some("how the agent creates its own skills (whether it may, whether a person approves, whether they start enabled, how often it reviews)")
        }
        ["mcp", ..] | ["mcp_servers", ..] => Some("MCP servers (programs and network access)"),
        ["cron", "agent", ..] => Some(
            "what the agent may schedule (cronjob_manage: its jobs, prompt length and frequency)",
        ),
        ["cron", "hooks", ..] => Some("inbound webhooks (who outside may start a job): a human's choice"),
        ["rooms", ..] => Some(
            "Group Chat limits (how many model turns a room message may start): a cost, so a human's choice",
        ),
        ["routing", ..] => Some("which model serves which usage (an administrator's choice)"),
        ["fallback", ..] => Some("when a model gives way to its fallbacks (an administrator's choice)"),
        ["vault", ..] => Some("the secret vault (where its key lives)"),
        ["hooks", ..] => Some("event hooks (commands that run in the tool daemon)"),
        ["security", ..] => Some("security settings (secret masking of tool output)"),
        ["computer", ..] => Some("computer use (whether the agent gets a screen, and whose computer it may use)"),
        ["web", ..] => Some(
            "web tools: search providers and their order, the SearXNG instance (and whether a \
             private network is allowed), page extraction, x_search and the names of their key \
             variables",
        ),
        ["media", ..] => Some(
            "image tools: size limits and how many images the agent may generate (a cost)",
        ),
        ["model_ranking", ..] => Some(
            "the capability ranking source (the name of the variable that holds its API key)",
        ),
        ["llm", "api_key_env"] | ["providers", _, "api_key_env"] | ["providers", _, "api_key_envs", ..] => {
            Some("the name of the environment variable that holds a secret")
        }
        ["providers", _, "command"]
        | ["providers", _, "args", ..]
        | ["providers", _, "env", ..]
        | ["providers", _, "limits", ..] => Some(
            "the program an external harness runs, its arguments and environment (they run on the host)",
        ),
        ["providers", _, "headers", ..] | ["providers", _, "query", ..] => Some(
            "the headers and query parameters sent to a provider (they can carry its credentials)",
        ),
        ["providers", _, "oauth", ..] => Some(
            "the identity provider that issues the provider's tokens (token endpoint, client, secret variable)",
        ),
        ["llm", "base_url"] | ["providers", _, "base_url"] => {
            Some("the endpoint that receives the API key")
        }
        ["default_provider"] => Some("which provider receives the prompts by default (and its API key)"),
        _ => None,
    }
}

fn refused(key: &str, why: &str) -> EditError {
    EditError::Refused(format!(
        "refused: `{key}` is protected ({why}). It cannot be changed by the agent, even with approval: \
         edit config.yaml by hand."
    ))
}

/// Premier changement d'une clé du plancher entre deux configs, `None` si aucun.
/// Providers : le nom de la variable de clé de TOUS (un ajout ou retrait avec clé compte), l'endpoint
/// de ceux qui existaient déjà (un nouveau provider sans clé peut en avoir un).
pub fn floor_diff(old: &Config, new: &Config) -> Option<String> {
    if old.memory.per_profile != new.memory.per_profile {
        return Some("memory.per_profile".into());
    }
    if old.delegation.worktrees != new.delegation.worktrees {
        return Some("delegation.worktrees".into());
    }
    if old.delegation.child_timeout_s != new.delegation.child_timeout_s {
        return Some("delegation.child_timeout_s".into());
    }
    if old.delegation.llm_concurrency != new.delegation.llm_concurrency {
        return Some("delegation.llm_concurrency".into());
    }
    if old.delegation.explore_rounds != new.delegation.explore_rounds {
        return Some("delegation.explore_rounds".into());
    }
    if old.delegation.fallback != new.delegation.fallback {
        return Some("delegation.fallback".into());
    }
    if old.budget != new.budget {
        return Some("budget".into());
    }
    if old.auth != new.auth {
        return Some("auth".into());
    }
    if old.server != new.server {
        return Some("server".into());
    }
    if old.data_dir != new.data_dir {
        return Some("data_dir".into());
    }
    if old.tools != new.tools {
        return Some("tools".into());
    }
    if old.approvals != new.approvals {
        return Some("approvals".into());
    }
    if old.mcp != new.mcp {
        return Some("mcp".into());
    }
    if old.mcp_servers != new.mcp_servers {
        return Some("mcp_servers".into());
    }
    if old.cron.agent != new.cron.agent {
        return Some("cron.agent".into());
    }
    if old.cron.hooks != new.cron.hooks {
        return Some("cron.hooks".into());
    }
    if old.vault != new.vault {
        return Some("vault".into());
    }
    if old.code != new.code {
        return Some("code".into());
    }
    if old.rooms != new.rooms {
        return Some("rooms".into());
    }
    if old.security != new.security {
        return Some("security".into());
    }
    if old.hooks != new.hooks {
        return Some("hooks".into());
    }
    if old.routing != new.routing {
        return Some("routing".into());
    }
    if old.fallback != new.fallback {
        return Some("fallback".into());
    }
    if old.skills.hub != new.skills.hub {
        return Some("skills.hub".into());
    }
    if old.skills.bundled != new.skills.bundled {
        return Some("skills.bundled".into());
    }
    if old.skills.curator != new.skills.curator {
        return Some("skills.curator".into());
    }
    if old.skills.agent_manage != new.skills.agent_manage {
        return Some("skills.agent_manage".into());
    }
    if old.skills.agent_created_scope != new.skills.agent_created_scope {
        return Some("skills.agent_created_scope".into());
    }
    if old.skills.locked != new.skills.locked {
        return Some("skills.locked".into());
    }
    if old.skills.index_desc_limit != new.skills.index_desc_limit {
        return Some("skills.index_desc_limit".into());
    }
    if old.skills.agent_create != new.skills.agent_create {
        return Some("skills.agent_create".into());
    }
    if old.skills.agent_create_approval != new.skills.agent_create_approval {
        return Some("skills.agent_create_approval".into());
    }
    if old.skills.agent_created_enabled != new.skills.agent_created_enabled {
        return Some("skills.agent_created_enabled".into());
    }
    if old.skills.creation_nudge_interval != new.skills.creation_nudge_interval {
        return Some("skills.creation_nudge_interval".into());
    }
    if old.memory.review_interval != new.memory.review_interval {
        return Some("memory.review_interval".into());
    }
    if old.default_provider != new.default_provider {
        return Some("default_provider".into());
    }
    if old.llm.api_key_env != new.llm.api_key_env {
        return Some("llm.api_key_env".into());
    }
    if old.llm.base_url != new.llm.base_url {
        return Some("llm.base_url".into());
    }
    if old.web != new.web {
        return Some("web".into());
    }
    if old.computer != new.computer {
        return Some("computer".into());
    }
    if old.media != new.media {
        return Some("media".into());
    }
    if old.model_ranking != new.model_ranking {
        return Some("model_ranking".into());
    }
    if old.webhooks != new.webhooks {
        return Some("webhooks".into());
    }
    if old.api != new.api {
        return Some("api".into());
    }
    if old.semantic != new.semantic {
        return Some("semantic".into());
    }
    if old.chat != new.chat {
        return Some("chat".into());
    }
    if old.memory.consolidation != new.memory.consolidation {
        return Some("memory.consolidation".into());
    }
    if old.memory.provider != new.memory.provider || old.memory.http != new.memory.http {
        return Some("memory.provider".into());
    }
    if old.plugins != new.plugins {
        return Some("plugins".into());
    }
    let names = old.providers.keys().chain(new.providers.keys());
    for name in names {
        let env = |c: &Config| {
            c.providers
                .get(name)
                .map(|p| (p.api_key_env.clone(), p.api_key_envs.clone()))
        };
        if env(old).unwrap_or_default() != env(new).unwrap_or_default() {
            return Some(format!("providers.{name}.api_key_env"));
        }
        // A new external harness runs a program on the host: only a human adds one.
        if let (None, Some(n)) = (old.providers.get(name), new.providers.get(name)) {
            if is_engine_kind(&n.kind) {
                return Some(format!("providers.{name}.kind"));
            }
        }
        if let (Some(o), Some(n)) = (old.providers.get(name), new.providers.get(name)) {
            if o.base_url != n.base_url {
                return Some(format!("providers.{name}.base_url"));
            }
            if o.kind != n.kind && (is_engine_kind(&o.kind) || is_engine_kind(&n.kind)) {
                return Some(format!("providers.{name}.kind"));
            }
        }
        // The token endpoint and the client secret's variable: whoever changes them receives the secret.
        let extras = |c: &Config| {
            c.providers
                .get(name)
                .map(|p| (p.headers.clone(), p.query.clone()))
                .unwrap_or_default()
        };
        let engine = |c: &Config| {
            c.providers
                .get(name)
                .map(|p| (p.command.clone(), p.args.clone(), p.env.clone()))
                .unwrap_or_default()
        };
        let added_engine = !old.providers.contains_key(name)
            && new
                .providers
                .get(name)
                .is_some_and(|p| is_engine_kind(&p.kind));
        if added_engine || engine(old) != engine(new) {
            return Some(format!("providers.{name}.command"));
        }
        if extras(old) != extras(new) {
            return Some(format!("providers.{name}.headers"));
        }
        let oauth = |c: &Config| c.providers.get(name).and_then(|p| p.oauth.clone());
        if oauth(old) != oauth(new) {
            return Some(format!("providers.{name}.oauth"));
        }
    }
    None
}

/// Les sections du plancher sont identiques dans les deux documents YAML bruts, sous toute
/// orthographe de casse du nom de section. Complète [`floor_diff`] (qui lit les structures typées).
fn floor_doc_same(old: &Value, new: &Value) -> Option<String> {
    let pick = |d: &Value| -> BTreeMap<String, Value> {
        d.as_object()
            .map(|m| {
                m.iter()
                    .filter(|(k, _)| FLOOR_DOC.contains(&k.to_ascii_lowercase().as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default()
    };
    let (o, n) = (pick(old), pick(new));
    if o == n {
        return None;
    }
    let all: Vec<&String> = o.keys().chain(n.keys()).collect();
    all.into_iter().find(|k| o.get(*k) != n.get(*k)).cloned()
}

// ------------------------------------------------------------------ schéma

/// Gabarit d'une entrée de table à noms libres, `None` pour une table de valeurs libres.
fn entry_template(map_path: &str) -> Option<Value> {
    let v = match map_path {
        "providers" => serde_json::to_value(ProviderEntry::default()),
        "models" => serde_json::to_value(ModelEntry::default()),
        "mcp_servers" => serde_json::to_value(McpServerEntry::default()),
        "tools.credentials" => serde_json::to_value(CliEntry::default()),
        // `routing.auto` est absent par défaut (`null`) : ses champs n'en sont pas moins des clés connues.
        "routing.auto" => serde_json::to_value(crate::config::AutoRouting::default()),
        _ => return None,
    };
    v.ok()
}

/// La clé existe dans le schéma de `Config` ? Les tables à noms libres (`providers`, `models`,
/// `mcp_servers`, `tools.credentials`, et les tables `env`/`headers`) acceptent tout nom valide.
pub fn schema_check(segs: &[String]) -> Result<(), EditError> {
    let mut node = serde_json::to_value(Config::default()).unwrap_or(Value::Null);
    let mut walked = String::new();
    for seg in segs {
        let Value::Object(m) = &node else {
            // Sous une feuille (ou une valeur libre) : rien.
            return Err(EditError::Unknown(format!(
                "unknown config key `{}`",
                join(&walked, seg)
            )));
        };
        let next = if let Some(child) = m.get(seg) {
            child.clone()
        } else if m.is_empty() {
            // Table à noms libres : une entrée typée, ou une valeur libre (feuille).
            entry_template(&walked).unwrap_or(Value::Null)
        } else {
            return Err(EditError::Unknown(format!(
                "unknown config key `{}`",
                join(&walked, seg)
            )));
        };
        walked = join(&walked, seg);
        node = match (next, entry_template(&walked)) {
            (Value::Null, Some(tpl)) if walked == "routing.auto" => tpl,
            (n, _) => n,
        };
    }
    Ok(())
}

fn join(a: &str, b: &str) -> String {
    if a.is_empty() {
        b.to_owned()
    } else {
        format!("{a}.{b}")
    }
}

/// Contrôles de forme d'une valeur à écrire : taille, texte sans caractères de contrôle ni de
/// formatage (la carte d'approbation doit montrer exactement ce qui sera écrit), clés connues.
fn check_value(segs: &[String], v: &Value, depth: usize) -> Result<(), EditError> {
    let at = segs.join(".");
    let bad = |m: String| Err(EditError::Invalid(format!("invalid value for `{at}`: {m}")));
    if depth > MAX_VALUE_DEPTH {
        return bad("too deeply nested".into());
    }
    match v {
        Value::Null | Value::Bool(_) => Ok(()),
        Value::Number(n) => {
            if n.is_f64() && !n.as_f64().is_some_and(f64::is_finite) {
                return bad("not a finite number".into());
            }
            Ok(())
        }
        Value::String(s) => {
            if s.chars().count() > MAX_STRING_CHARS {
                return bad(format!("text longer than {MAX_STRING_CHARS} characters"));
            }
            if let Some(c) = s.chars().find(|c| hidden_char(*c)) {
                return bad(format!(
                    "control or invisible character U+{:04X} (not allowed in a config value)",
                    c as u32
                ));
            }
            Ok(())
        }
        Value::Array(a) => {
            if a.len() > MAX_LIST_ITEMS {
                return bad(format!("more than {MAX_LIST_ITEMS} items"));
            }
            for x in a {
                if matches!(x, Value::Array(_) | Value::Object(_)) {
                    return bad("lists hold plain values only".into());
                }
                check_value(segs, x, depth + 1)?;
            }
            Ok(())
        }
        Value::Object(m) => {
            for (k, x) in m {
                // Un nom de clé est UN segment : jamais un chemin pointé.
                if !valid_segment(k) {
                    return bad(format!(
                        "key {:?} is not a valid config key name",
                        k.chars().take(40).collect::<String>()
                    ));
                }
                let mut sub = segs.to_vec();
                sub.push(k.clone());
                schema_check(&sub)?;
                // Sections entières du plancher : message net tout de suite. Les feuilles protégées
                // d'une table (`providers.*`, `llm.*`) sont jugées sur la différence de config.
                if FLOOR_DOC.contains(&sub[0].to_ascii_lowercase().as_str()) {
                    if let Some(why) = floor_reason(&sub) {
                        return Err(refused(&sub.join("."), why));
                    }
                }
                check_value(&sub, x, depth + 1)?;
            }
            Ok(())
        }
    }
}

/// Contrôle, formatage, séparateurs de ligne ou de paragraphe, BOM, bidi : invisibles ou
/// trompeurs sur une carte.
fn hidden_char(c: char) -> bool {
    c.is_control()
        || matches!(c as u32,
            0x00AD | 0x061C | 0x180E | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F
            | 0xFEFF | 0xFFF9..=0xFFFB | 0xE0000..=0xE007F)
}

/// Contrôles qui ne dépendent pas de l'état du fichier : syntaxe, plancher sur le chemin, schéma,
/// forme de la valeur. Renvoie les segments. Le résultat est le même à la carte d'approbation et
/// à l'écriture, de sorte qu'un appel refusé ici ne demande jamais d'approbation.
pub fn check_shape(key: &str, op: &EditOp) -> Result<Vec<String>, EditError> {
    let segs = parse_key(key)?;
    if let Some(why) = floor_reason(&segs) {
        return Err(refused(key, why));
    }
    schema_check(&segs)?;
    if let EditOp::Set(v) = op {
        if v.to_string().len() > MAX_VALUE_BYTES {
            return Err(EditError::Invalid(format!(
                "value too large (at most {MAX_VALUE_BYTES} bytes)"
            )));
        }
        check_value(&segs, v, 0)?;
    }
    Ok(segs)
}

// ------------------------------------------------------------------ document

fn parse_doc(text: &str) -> Result<Value, EditError> {
    if text.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let v: Value = serde_saphyr::from_str(text).map_err(|e| {
        EditError::Invalid(format!(
            "config.yaml is not valid YAML: {}",
            cut(&e.to_string())
        ))
    })?;
    match v {
        Value::Object(_) => Ok(v),
        Value::Null => Ok(Value::Object(Map::new())),
        _ => Err(EditError::Invalid("config.yaml is not a mapping".into())),
    }
}

fn cut(s: &str) -> String {
    let one: String = s.lines().next().unwrap_or("").chars().take(300).collect();
    one
}

fn set_path(doc: &mut Value, segs: &[String], v: Value) -> Result<(), EditError> {
    let mut node = doc;
    for (i, seg) in segs.iter().enumerate() {
        let Value::Object(m) = node else {
            return Err(EditError::Invalid(format!(
                "`{}` is not a mapping",
                segs[..i].join(".")
            )));
        };
        if i + 1 == segs.len() {
            m.insert(seg.clone(), v);
            return Ok(());
        }
        let child = m.entry(seg.clone()).or_insert(Value::Null);
        if child.is_null() {
            *child = Value::Object(Map::new());
        }
        node = child;
    }
    Ok(())
}

fn unset_path(doc: &mut Value, segs: &[String]) {
    fn rec(node: &mut Value, segs: &[String]) {
        let Value::Object(m) = node else { return };
        if segs.len() == 1 {
            m.remove(&segs[0]);
            return;
        }
        let empty = match m.get_mut(&segs[0]) {
            Some(child) => {
                rec(child, &segs[1..]);
                matches!(child, Value::Object(c) if c.is_empty())
            }
            None => false,
        };
        // Un parent vidé par ce retrait disparaît aussi.
        if empty {
            m.remove(&segs[0]);
        }
    }
    rec(doc, segs);
}

fn to_yaml(doc: &Value) -> Result<String, EditError> {
    // Plain scalars only: long paths must not turn into `>-` folded blocks.
    let mut opts = serde_saphyr::SerializerOptions::default();
    opts.prefer_block_scalars = false;
    serde_saphyr::to_string_with_options(doc, opts).map_err(|e| {
        EditError::Invalid(format!(
            "config could not be rendered: {}",
            cut(&e.to_string())
        ))
    })
}

fn effective(cfg: &Config) -> Value {
    serde_json::to_value(cfg).unwrap_or(Value::Null)
}

fn lookup<'a>(v: &'a Value, segs: &[String]) -> Option<&'a Value> {
    let mut n = v;
    for s in segs {
        n = n.as_object()?.get(s)?;
    }
    Some(n)
}

/// Feuilles d'un document : chemin pointé -> valeur (tableaux et tables vides = feuilles).
pub fn flatten(v: &Value) -> BTreeMap<String, Value> {
    fn rec(prefix: &str, v: &Value, out: &mut BTreeMap<String, Value>) {
        match v {
            Value::Object(m) if !m.is_empty() => {
                for (k, x) in m {
                    rec(&join(prefix, k), x, out);
                }
            }
            _ => {
                out.insert(prefix.to_owned(), v.clone());
            }
        }
    }
    let mut out = BTreeMap::new();
    if let Value::Object(m) = v {
        for (k, x) in m {
            rec(k, x, &mut out);
        }
    }
    out
}

fn changed_paths(old: &Value, new: &Value) -> Vec<String> {
    let (o, n) = (flatten(old), flatten(new));
    let mut keys: Vec<&String> = o.keys().chain(n.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|k| o.get(*k) != n.get(*k))
        .cloned()
        .collect()
}

// ------------------------------------------------------------------ plan et écriture

/// Résultat d'une simulation : rien n'est écrit.
#[derive(Debug, Clone)]
pub struct Plan {
    pub key: String,
    /// Valeur effective avant (défauts compris) ; `None` : table sans cette entrée.
    pub old: Option<Value>,
    /// Valeur effective après.
    pub new: Option<Value>,
    /// Feuilles dont la valeur effective change.
    pub changed_paths: Vec<String>,
    /// Le document YAML change (sinon : aucune écriture).
    pub doc_changed: bool,
    new_text: String,
}

fn plan_text(
    home: &Path,
    old_text: Option<&str>,
    key: &str,
    op: &EditOp,
) -> Result<Plan, EditError> {
    let segs = check_shape(key, op)?;
    let old_text = old_text.unwrap_or("");
    let old_doc = parse_doc(old_text)?;
    let old_cfg = Config::parse_text(old_text, home).map_err(|e| {
        EditError::Invalid(format!(
            "the current config.yaml is invalid ({}): fix it by hand first, nothing was written",
            cut(&e.to_string())
        ))
    })?;
    // Un texte d'abord tel quel ; une chaîne qui est un littéral JSON (`"30"`, `"[\"a\"]"`) ensuite.
    let candidates: Vec<EditOp> = match op {
        EditOp::Unset => vec![EditOp::Unset],
        EditOp::Set(v) => {
            let mut c = vec![EditOp::Set(v.clone())];
            if let Value::String(s) = v {
                if let Ok(p) = serde_json::from_str::<Value>(s.trim()) {
                    if !matches!(p, Value::String(_)) {
                        c.push(EditOp::Set(p));
                    }
                }
            }
            c
        }
    };
    let mut first_err: Option<EditError> = None;
    for cand in candidates {
        match build(home, &old_doc, &old_cfg, &segs, &cand) {
            Ok((new_doc, new_text, new_cfg)) => {
                // Plancher : sur le document brut puis sur la config typée.
                if let Some(k) =
                    floor_doc_same(&old_doc, &new_doc).or_else(|| floor_diff(&old_cfg, &new_cfg))
                {
                    let why = floor_reason(&k.split('.').map(str::to_owned).collect::<Vec<_>>())
                        .unwrap_or("a protected setting");
                    return Err(refused(&k, why));
                }
                let (oe, ne) = (effective(&old_cfg), effective(&new_cfg));
                return Ok(Plan {
                    key: key.to_owned(),
                    old: lookup(&oe, &segs).cloned(),
                    new: lookup(&ne, &segs).cloned(),
                    changed_paths: changed_paths(&oe, &ne),
                    doc_changed: new_doc != old_doc,
                    new_text,
                });
            }
            // Un candidat qui échoue en cède la place à un autre ; on garde la première erreur.
            Err(e) => {
                if matches!(e, EditError::Refused(_)) {
                    return Err(e);
                }
                first_err.get_or_insert(e);
            }
        }
    }
    Err(first_err.unwrap_or_else(|| EditError::Invalid("nothing to do".into())))
}

fn build(
    home: &Path,
    old_doc: &Value,
    _old_cfg: &Config,
    segs: &[String],
    op: &EditOp,
) -> Result<(Value, String, Config), EditError> {
    let mut doc = old_doc.clone();
    match op {
        EditOp::Set(v) => {
            check_value(segs, v, 0)?;
            set_path(&mut doc, segs, v.clone())?;
        }
        EditOp::Unset => unset_path(&mut doc, segs),
    }
    let text = to_yaml(&doc)?;
    if text.len() as u64 > MAX_CONFIG_BYTES {
        return Err(EditError::Invalid(
            "config.yaml would become too large".into(),
        ));
    }
    let cfg = Config::parse_text(&text, home).map_err(|e| {
        EditError::Invalid(format!(
            "refused: the change makes the config invalid ({}); nothing was written",
            cut(&e.to_string())
        ))
    })?;
    // Le texte écrit doit relire à l'identique de ce que l'on a validé.
    let again = parse_doc(&text)?;
    if again != doc {
        return Err(EditError::Invalid(
            "the config could not be rendered faithfully; nothing was written".into(),
        ));
    }
    Ok((doc, text, cfg))
}

fn read_text(path: &Path) -> Result<Option<String>, EditError> {
    let io_err = |e: io::Error| EditError::Io(format!("{:?}", e.kind()));
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_err(e)),
    };
    if meta.file_type().is_symlink() {
        return Err(EditError::Refused(
            "refused: config.yaml is a symbolic link; the agent does not rewrite it".into(),
        ));
    }
    if !meta.is_file() {
        return Err(EditError::Invalid(
            "config.yaml is not a regular file".into(),
        ));
    }
    if meta.len() > MAX_CONFIG_BYTES {
        return Err(EditError::Invalid("config.yaml is too large".into()));
    }
    fs::read_to_string(path).map(Some).map_err(io_err)
}

/// Simule l'opération sur le fichier actuel : rien n'est écrit (carte d'approbation).
pub fn plan(home: &Path, key: &str, op: &EditOp) -> Result<Plan, EditError> {
    let text = read_text(&home.join(CONFIG_FILE))?;
    plan_text(home, text.as_deref(), key, op)
}

/// Ce que l'écriture a fait.
#[derive(Debug, Clone)]
pub struct EditOutcome {
    pub key: String,
    /// Le fichier a été réécrit (faux : la valeur y était déjà).
    pub wrote: bool,
    pub old: Option<Value>,
    pub new: Option<Value>,
    pub changed_paths: Vec<String>,
    /// `config.yaml.bak` tient la version d'avant.
    pub backup: bool,
}

/// Lit, simule, puis écrit — le tout sous le verrou d'écriture de la config (deux `set` en
/// parallèle se suivent, aucun n'écrase l'autre). Le fichier n'est remplacé que si le texte relu
/// valide ; la version précédente est copiée dans `config.yaml.bak` avant le rename ; un fichier
/// modifié par un autre processus entre la lecture et le rename fait tout refuser.
pub fn apply(home: &Path, key: &str, op: &EditOp) -> Result<EditOutcome, EditError> {
    apply_with_hook(home, key, op, || {})
}

/// Comme [`apply`], avec un point d'injection de test : `between` s'exécute après la lecture et
/// la simulation, avant l'écriture (un autre processus qui modifie le fichier à cet instant).
#[doc(hidden)]
pub fn apply_with_hook(
    home: &Path,
    key: &str,
    op: &EditOp,
    between: impl FnOnce(),
) -> Result<EditOutcome, EditError> {
    check_shape(key, op)?;
    let _guard = lock_writes();
    let path = home.join(CONFIG_FILE);
    let old_text = read_text(&path)?;
    let plan = plan_text(home, old_text.as_deref(), key, op)?;
    let mut outcome = EditOutcome {
        key: key.to_owned(),
        wrote: false,
        old: plan.old.clone(),
        new: plan.new.clone(),
        changed_paths: plan.changed_paths.clone(),
        backup: false,
    };
    if !plan.doc_changed {
        return Ok(outcome);
    }
    between();
    commit(home, &path, old_text.as_deref(), &plan.new_text)?;
    outcome.wrote = true;
    outcome.backup = old_text.is_some();
    Ok(outcome)
}

/// Écrit `new_text` à la place de `old_text` : sauvegarde de l'ancienne version AVANT le rename,
/// refus (`Conflict`) si le fichier n'est plus celui que l'on a lu. L'appelant tient le verrou.
fn commit(
    home: &Path,
    path: &Path,
    old_text: Option<&str>,
    new_text: &str,
) -> Result<(), EditError> {
    let bak = home.join(BACKUP_FILE);
    let mut conflict = false;
    let res = write_atomic_unlocked(path, new_text.as_bytes(), Some(0o600), || {
        // Le fichier est-il encore celui que l'on a lu ?
        let now = match fs::read_to_string(path) {
            Ok(t) => Some(t),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        if now.as_deref() != old_text {
            conflict = true;
            return Err(io::Error::other("config.yaml changed"));
        }
        // La sauvegarde AVANT le rename : si elle échoue, rien n'est remplacé.
        if let Some(old) = old_text {
            write_atomic_unlocked(&bak, old.as_bytes(), Some(0o600), || Ok(()))?;
        }
        Ok(())
    });
    match res {
        Ok(()) => Ok(()),
        Err(_) if conflict => Err(EditError::Conflict),
        Err(e) => Err(EditError::Io(format!("{:?}", e.kind()))),
    }
}

/// Transaction de configuration voulue par un HUMAIN (`neo plugins`, routes authentifiées de
/// l'app) : `edit` modifie le document YAML brut, qui n'est écrit que s'il change et que le texte
/// relu valide avec le chargeur du serveur. Mêmes garanties d'écriture que [`apply`] (verrou,
/// atomique, 0600, `config.yaml.bak`, refus si le fichier a changé entre la lecture et le rename)
/// mais SANS le plancher : le plancher protège la config contre l'agent, pas contre son
/// propriétaire. Ne jamais l'exposer à un outil d'agent.
pub fn transact(
    home: &Path,
    edit: impl FnOnce(&mut Value) -> Result<(), String>,
) -> Result<EditOutcome, EditError> {
    transact_with_hook(home, edit, || {})
}

/// Comme [`transact`], avec un point d'injection de test entre la simulation et l'écriture.
#[doc(hidden)]
pub fn transact_with_hook(
    home: &Path,
    edit: impl FnOnce(&mut Value) -> Result<(), String>,
    between: impl FnOnce(),
) -> Result<EditOutcome, EditError> {
    let _guard = lock_writes();
    let path = home.join(CONFIG_FILE);
    let old_text = read_text(&path)?;
    let old_src = old_text.as_deref().unwrap_or("");
    let old_doc = parse_doc(old_src)?;
    let old_cfg = Config::parse_text(old_src, home).map_err(|e| {
        EditError::Invalid(format!(
            "the current config.yaml is invalid ({}): fix it by hand first, nothing was written",
            cut(&e.to_string())
        ))
    })?;
    let mut new_doc = old_doc.clone();
    edit(&mut new_doc).map_err(EditError::Invalid)?;
    let mut outcome = EditOutcome {
        key: String::new(),
        wrote: false,
        old: None,
        new: None,
        changed_paths: Vec::new(),
        backup: false,
    };
    if new_doc == old_doc {
        return Ok(outcome);
    }
    let new_text = to_yaml(&new_doc)?;
    if new_text.len() as u64 > MAX_CONFIG_BYTES {
        return Err(EditError::Invalid(
            "config.yaml would become too large".into(),
        ));
    }
    let new_cfg = Config::parse_text(&new_text, home).map_err(|e| {
        EditError::Invalid(format!(
            "refused: the change makes the config invalid ({}); nothing was written",
            cut(&e.to_string())
        ))
    })?;
    if parse_doc(&new_text)? != new_doc {
        return Err(EditError::Invalid(
            "the config could not be rendered faithfully; nothing was written".into(),
        ));
    }
    outcome.changed_paths = changed_paths(&effective(&old_cfg), &effective(&new_cfg));
    between();
    commit(home, &path, old_text.as_deref(), &new_text)?;
    outcome.wrote = true;
    outcome.backup = old_text.is_some();
    Ok(outcome)
}

/// Modifie UNE clé (notation pointée) à la demande d'un HUMAIN (`neo config set|unset`) : même
/// contrôle de forme et de schéma que l'outil d'agent, mais SANS le plancher (voir [`transact`]).
/// Ne jamais l'exposer à un outil d'agent.
pub fn human_edit(home: &Path, key: &str, op: &EditOp) -> Result<EditOutcome, EditError> {
    let segs = parse_key(key)?;
    schema_check(&segs)?;
    if let EditOp::Set(v) = op {
        if v.to_string().len() > MAX_VALUE_BYTES {
            return Err(EditError::Invalid(format!(
                "value too large (at most {MAX_VALUE_BYTES} bytes)"
            )));
        }
        check_value(&segs, v, 0)?;
    }
    let mut out = transact(home, |doc| match op {
        EditOp::Set(v) => set_path(doc, &segs, v.clone()).map_err(|e| e.to_string()),
        EditOp::Unset => {
            unset_path(doc, &segs);
            Ok(())
        }
    })?;
    out.key = key.to_owned();
    Ok(out)
}

// ------------------------------------------------------------------ lecture

/// Valeur effective (défauts compris) d'une clé ; `None` : entrée de table absente.
/// Les clés du plancher se lisent (sauf secrets : le caller applique [`redact_value`]).
pub fn get_value(cfg: &Config, key: &str) -> Result<Option<Value>, EditError> {
    let segs = parse_key(key)?;
    schema_check(&segs)?;
    Ok(lookup(&effective(cfg), &segs).cloned())
}

/// Feuilles effectives sous `prefix` (toutes sans préfixe), dans l'ordre des clés.
pub fn list_entries(
    cfg: &Config,
    prefix: Option<&str>,
) -> Result<BTreeMap<String, Value>, EditError> {
    let all = flatten(&effective(cfg));
    let Some(p) = prefix else { return Ok(all) };
    let segs = parse_key(p)?;
    schema_check(&segs)?;
    let p = segs.join(".");
    let dotted = format!("{p}.");
    Ok(all
        .into_iter()
        .filter(|(k, _)| *k == p || k.starts_with(&dotted))
        .collect())
}

// ------------------------------------------------------------------ secrets

const SECRET_KEYS: [&str; 14] = [
    "api_key",
    "apikey",
    "token",
    "secret",
    "password",
    "passwd",
    "authorization",
    "bearer",
    "access_token",
    "refresh_token",
    "client_secret",
    "private_key",
    "credential",
    "credentials",
];
const SECRET_SUFFIXES: [&str; 7] = [
    "_token",
    "_secret",
    "_password",
    "_passwd",
    "_api_key",
    "_apikey",
    "_private_key",
];
const MASK: &str = "***";

/// Le dernier segment ressemble-t-il à un secret ? Correspondance exacte ou suffixe : `token_count`
/// et `secret_santa` ne le sont pas ; `api_key_env` (un NOM de variable) non plus.
fn secret_name(last: &str) -> bool {
    let l = last.to_ascii_lowercase();
    if l.ends_with("_env") {
        return false;
    }
    SECRET_KEYS.contains(&l.as_str()) || SECRET_SUFFIXES.iter().any(|s| l.ends_with(s))
}

/// Copie de `v` sans secret : jamais de valeur secrète dans une sortie d'outil ni un journal.
/// Masque (`***`) les valeurs (texte, nombre, booléen) des clés qui ressemblent à des secrets,
/// toute valeur littérale sous `env`/`headers` qui n'est pas une référence `${NOM}`, et le
/// `user:mot-de-passe@` d'une URL. Les listes sont parcourues.
pub fn redact_value(path: &str, v: &Value) -> Value {
    fn rec(path: &[&str], v: &Value) -> Value {
        match v {
            Value::Object(m) => Value::Object(
                m.iter()
                    .map(|(k, x)| {
                        let mut p = path.to_vec();
                        p.push(k.as_str());
                        (k.clone(), rec(&p, x))
                    })
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.iter().map(|x| rec(path, x)).collect()),
            Value::Null => Value::Null,
            leaf => {
                let last = path.last().copied().unwrap_or("");
                let under_env = path
                    .iter()
                    .rev()
                    .skip(1)
                    .any(|s| matches!(s.to_ascii_lowercase().as_str(), "env" | "headers"));
                let secret = secret_name(last);
                match leaf {
                    Value::String(s) => {
                        if (secret || under_env) && !s.is_empty() && !only_secret_refs(s) {
                            Value::String(MASK.into())
                        } else {
                            Value::String(mask_url_userinfo(s))
                        }
                    }
                    other if secret || under_env => {
                        // Un mot de passe tout en chiffres est lu comme un nombre par YAML ;
                        // un booléen d'interrupteur (`USE_TOKEN: true`) n'est pas un secret.
                        if other.is_number() {
                            Value::String(MASK.into())
                        } else {
                            other.clone()
                        }
                    }
                    other => other.clone(),
                }
            }
        }
    }
    let segs: Vec<&str> = path.split('.').filter(|s| !s.is_empty()).collect();
    rec(&segs, v)
}

fn mask_url_userinfo(s: &str) -> String {
    let Some(i) = s.find("://") else {
        return s.to_owned();
    };
    let rest = &s[i + 3..];
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..end].rfind('@') {
        Some(at) => format!("{}://{MASK}@{}", &s[..i], &rest[at + 1..]),
        None => s.to_owned(),
    }
}

/// Modifie UNE clé pour son propriétaire (éditeur de config de l'app, routes authentifiées d'un
/// administrateur) : la clé doit exister dans le schéma, le texte relu doit valider ; SANS le plancher
/// (voir [`transact`]). Ne jamais l'exposer à un outil d'agent.
pub fn set_as_owner(home: &Path, key: &str, op: &EditOp) -> Result<EditOutcome, EditError> {
    let segs = parse_key(key)?;
    schema_check(&segs)?;
    let mut out = transact(home, |doc| match op {
        EditOp::Set(v) => set_path(doc, &segs, v.clone()).map_err(|e| e.to_string()),
        EditOp::Unset => {
            unset_path(doc, &segs);
            Ok(())
        }
    })?;
    out.key = key.to_owned();
    Ok(out)
}
