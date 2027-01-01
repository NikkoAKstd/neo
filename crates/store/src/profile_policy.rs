//! Droits par profil : la surcharge de politique que la `config.yaml` d'un profil nommé
//! peut porter, sa validation contre la configuration GLOBALE et la politique effective qui en
//! résulte.
//!
//! # Règle (superposition, voir `docs/fr/contributing/security/threat-model-profiles.md`)
//! Une clé PRÉSENTE de la configuration d'un profil REMPLACE celle du global, dans les deux sens : un
//! profil peut être plus permissif ou plus strict. Une clé absente (ou `null`) reprend le global. Une
//! valeur invalide (casse inconnue, motif vide, liste trop longue, réseau mal formé...) est REFUSÉE
//! ([`PolicyError`], message qui nomme la clé) : ni ignorée, ni appliquée. Une configuration refusée à
//! la lecture (fichier modifié à la main) empêche d'ouvrir une session du profil, avec ce message.
//!
//! - `approvals.mode` : `manual`, `smart` ou `off`, sans lien avec celui du global ;
//! - `approvals.deny` et `approvals.allow` : la liste du profil REMPLACE celle du global (`[]` la vide) ;
//! - `approvals.cron_mode` : `deny`, `card` ou `approve` ;
//! - `tools.network` : `open`, `allowlist` ou `deny`, validé seulement. Le démon applique TOUJOURS son
//!   propre plafond (`tools-network`) à ce que le serveur lui envoie : un profil n'ouvre jamais plus que
//!   l'administrateur n'a donné au démon ;
//! - `tools.packages` : `deny` ou `approve` (`approve` exige un registre joignable par le réseau du profil) ;
//! - `tools.credentials` : ses propres commandes (voir le module) ;
//! - `tools.roots` : liste de `{name, path?, mode?}` ; chaque nom doit être une racine du global, chemin
//!   identique s'il est donné, `mode` omis = `ro`, jamais plus ouvert que le global ; `[]` = aucune racine.
//!   Les dossiers de l'hôte sont une décision d'administrateur (config globale ET liste du démon) : un
//!   profil choisit parmi eux, il n'en ajoute pas ;
//! - `models.allowed` : liste d'alias de modèles DÉCLARÉS au global ; absente = tous ; présente = seulement
//!   ceux-là (sessions, secours, routage, `config.set model`, tâches Kanban, créneaux auxiliaires) ;
//!   vide refusée (le profil ne pourrait plus répondre) ;
//! - `hooks` : restrictions seulement (jamais un hook de plus, jamais d'assouplissement) : exécuter des
//!   commandes de plus est une décision d'administrateur.
//!
//! Le plancher dur (hardline, fichiers sensibles, SSRF) n'est pas un réglage : il ne figure ni dans la
//! configuration d'un profil ni dans la politique effective, et s'applique à tous les profils.
//!
//! # Écriture
//! Les clés `approvals` et `tools` de `profiles/<id>/config.yaml` ne sont écrites que par
//! [`crate::profiles::ProfileRegistry::set_policy`] (route RPC authentifiée de l'app, ou à la
//! main). L'outil `config` de l'agent ne les atteint pas : il n'écrit que le `config.yaml` racine.

use std::fmt;

use neo_core::netpolicy::{NetMode, NetSettings};
use neo_core::profile_policy::EffectivePolicy;
use neo_core::roots::{RootMode, RootSpec};
use neo_core::{ApprovalMode, ApprovalPolicy, CronMode, PackagesMode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::config::{Config, MAX_APPROVAL_GLOBS, MAX_APPROVAL_GLOB_BYTES};

/// Refus d'une surcharge : jamais le chemin d'un dossier, jamais le texte d'un secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyError(pub String);

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PolicyError {}

fn bad<T>(m: impl Into<String>) -> Result<T, PolicyError> {
    Err(PolicyError(m.into()))
}

/// `approvals:` d'un profil : chaque clé absente hérite du global.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileApprovals {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ApprovalMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deny: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron_mode: Option<CronMode>,
}

/// Une racine d'un profil : le nom d'une racine du global.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileRoot {
    pub name: String,
    /// Facultatif ; s'il est donné il doit être celui du global.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Absent : `ro`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<RootMode>,
}

/// `tools:` d'un profil.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileTools {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roots: Option<Vec<ProfileRoot>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packages: Option<PackagesMode>,
    /// Commandes à identifiants (`cli_run`) du profil. Présent : REMPLACE celles du global (même
    /// validation que `tools.credentials` du global) ; `{}` : aucune. Absent : celles du global.
    /// Les secrets restent dans le `.env` partagé : seules des références `${NOM}` figurent ici.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credentials: Option<std::collections::BTreeMap<String, crate::config::CliEntry>>,
    /// Groupes d'outils offerts aux NOUVELLES conversations du profil (`web`, `terminal`, `file`,
    /// `code_execution`, `skills`, `memory`, `clarify`, `delegation`) : un groupe absent de la liste
    /// n'est pas offert. Absent : tous (ceux du global). Ne fait que RETIRER des outils : jamais un
    /// outil que le global n'offre pas. `[]` retire tous les groupes ci-dessus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolsets: Option<Vec<String>>,
    /// Outils MCP (`serveur/outil`, `serveur/*`) que l'agent s'autorise : il ne fait que RESTREINDRE ce
    /// que la configuration globale (`mcp.agent_tools`, serveurs, `tools.exclude`) lui laisse déjà.
    /// Absent : tout ce que le global lui laisse. `[]` : aucun outil MCP.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_tools: Option<Vec<String>>,
}

/// `models:` d'un profil (la seule clé permise : `allowed`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileModels {
    /// Alias déclarés que le profil peut utiliser (absent : tous).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed: Option<Vec<String>>,
}

/// `hooks:` d'un profil : il ne peut que RESTREINDRE les hooks du global (jamais en ajouter, jamais
/// assouplir ; les hooks `pre_tool_call` ne se retirent pas). Chaque clé absente hérite du global.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileHooks {
    /// `false` : aucun hook informatif pour ce profil. `true` : sans effet (c'est le global).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub informative: Option<bool>,
    /// `false` : un hook ne réécrit pas les arguments. `true` n'est permis que si le global le permet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modify: Option<bool>,
    /// `deny` : un hook muet refuse l'appel. `allow` n'est permis que si le global dit `allow`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_timeout: Option<String>,
    /// Délai d'un hook au plus, secondes (1..=30) ; jamais au-dessus de celui du global.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_s: Option<u64>,
}

/// Plus d'alias qu'il n'y a de modèles déclarés possibles.
const MAX_ALLOWED_MODELS: usize = 64;

/// La surcharge de politique d'un profil.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfilePolicyDoc {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvals: Option<ProfileApprovals>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<ProfileTools>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<ProfileModels>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks: Option<ProfileHooks>,
}

impl ProfilePolicyDoc {
    /// Aucune surcharge.
    pub fn is_empty(&self) -> bool {
        self.approvals.is_none()
            && self.tools.is_none()
            && self.models.is_none()
            && self.hooks.is_none()
    }

    /// Lit les clés `approvals` et `tools` d'un document `config.yaml` de profil. Une forme
    /// inattendue (texte au lieu d'une liste, clé inconnue, casse inconnue...) est une erreur, pas
    /// un abandon silencieux.
    pub fn from_config_map(map: &Map<String, Value>) -> Result<ProfilePolicyDoc, PolicyError> {
        let mut doc = ProfilePolicyDoc::default();
        for (key, slot) in [("approvals", 0), ("tools", 1), ("models", 2), ("hooks", 3)] {
            let Some(v) = map.get(key) else { continue };
            if v.is_null() {
                continue;
            }
            let wrong = |e: serde_json::Error| {
                PolicyError(format!("profile config.yaml: `{key}` is invalid ({e})"))
            };
            match slot {
                0 => doc.approvals = Some(serde_json::from_value(v.clone()).map_err(wrong)?),
                1 => doc.tools = Some(serde_json::from_value(v.clone()).map_err(wrong)?),
                2 => doc.models = Some(serde_json::from_value(v.clone()).map_err(wrong)?),
                _ => doc.hooks = Some(serde_json::from_value(v.clone()).map_err(wrong)?),
            }
        }
        Ok(doc)
    }

    /// Lit les clés `approvals` et `tools` du texte d'un `config.yaml` de profil, avec les types de
    /// la surcharge (les mots `off`, `no`... restent des mots). Toute autre clé est ignorée.
    pub fn from_yaml(text: &str) -> Result<ProfilePolicyDoc, PolicyError> {
        #[derive(Deserialize)]
        struct File {
            #[serde(default)]
            approvals: Option<ProfileApprovals>,
            #[serde(default)]
            tools: Option<ProfileTools>,
            #[serde(default)]
            models: Option<ProfileModels>,
            #[serde(default)]
            hooks: Option<ProfileHooks>,
        }
        match serde_saphyr::from_str::<Option<File>>(text) {
            Ok(f) => {
                let f = f.unwrap_or(File {
                    approvals: None,
                    tools: None,
                    models: None,
                    hooks: None,
                });
                Ok(ProfilePolicyDoc {
                    approvals: f.approvals,
                    tools: f.tools,
                    models: f.models,
                    hooks: f.hooks,
                })
            }
            Err(e) => bad(format!(
                "profile config.yaml: `approvals`, `tools` or `models` is invalid, or the file is \
                 not a mapping ({})",
                shown_long(&e.to_string())
            )),
        }
    }

    /// Lit une valeur JSON de la forme `{approvals?, tools?, models?}` (route `profiles.configure`).
    pub fn from_json(v: &Value) -> Result<ProfilePolicyDoc, PolicyError> {
        let Value::Object(map) = v else {
            return bad("permissions must be an object");
        };
        if let Some(k) = map
            .keys()
            .find(|k| !matches!(k.as_str(), "approvals" | "tools" | "models" | "hooks"))
        {
            return bad(format!("permissions: unknown key `{}`", shown(k)));
        }
        ProfilePolicyDoc::from_config_map(map)
    }

    /// Les clés à écrire dans `config.yaml` (`approvals`, `tools`, `models`).
    pub fn to_config_entries(&self) -> Map<String, Value> {
        let mut m = Map::new();
        if let Some(a) = &self.approvals {
            if let Ok(v) = serde_json::to_value(a) {
                m.insert("approvals".into(), v);
            }
        }
        if let Some(t) = &self.tools {
            if let Ok(v) = serde_json::to_value(t) {
                m.insert("tools".into(), v);
            }
        }
        if let Some(t) = &self.models {
            if let Ok(v) = serde_json::to_value(t) {
                m.insert("models".into(), v);
            }
        }
        if let Some(t) = &self.hooks {
            if let Ok(v) = serde_json::to_value(t) {
                m.insert("hooks".into(), v);
            }
        }
        m
    }
}

fn shown_long(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(160)
        .collect()
}

/// Nom court et sans caractère de contrôle, pour un message.
fn shown(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(48).collect()
}

fn check_globs(name: &str, list: &[String]) -> Result<(), PolicyError> {
    if list.len() > MAX_APPROVAL_GLOBS {
        return bad(format!(
            "approvals.{name} holds at most {MAX_APPROVAL_GLOBS} entries"
        ));
    }
    if list.iter().any(|g| {
        g.trim().is_empty() || g.len() > MAX_APPROVAL_GLOB_BYTES || g.chars().any(char::is_control)
    }) {
        return bad(format!(
            "approvals.{name}: each entry must be 1..={MAX_APPROVAL_GLOB_BYTES} bytes, not blank \
             and without control characters"
        ));
    }
    Ok(())
}

/// Valide la configuration d'un profil et rend sa politique effective. Une clé présente remplace
/// celle du global, dans les deux sens ; le global fournit les clés absentes. Les listes de racines
/// et `hooks` restent bornés par le global (voir le module).
pub fn resolve(global: &Config, doc: &ProfilePolicyDoc) -> Result<EffectivePolicy, PolicyError> {
    let g_pol = global.approval_policy();
    let mut pol: ApprovalPolicy = g_pol.clone();

    // Superposition (docs/fr/contributing/security/threat-model-profiles.md) : une
    // clé présente REMPLACE celle du global, dans les deux sens (un profil peut être plus permissif
    // ou plus strict). Ce qui reste borné : le plancher dur, les plafonds du démon (racines, réseau),
    // et le fait que seule une personne écrit cette configuration.
    if let Some(a) = &doc.approvals {
        if let Some(m) = a.mode {
            pol.mode = m;
        }
        if let Some(c) = a.cron_mode {
            pol.cron_mode = c;
        }
        if let Some(deny) = &a.deny {
            check_globs("deny", deny)?;
            pol.deny = deny.clone();
        }
        if let Some(allow) = &a.allow {
            check_globs("allow", allow)?;
            pol.allow = allow.clone();
        }
    }

    let mut roots: Vec<RootSpec> = global.tools.roots.clone();
    let mut roots_restricted = false;
    let mut network = global.tools.network.clone();
    let mut packages = g_pol.packages;
    let mut packages_given = false;

    if let Some(t) = &doc.tools {
        if let Some(sets) = &t.toolsets {
            if sets.len() > 16
                || sets.iter().enumerate().any(|(i, n)| {
                    n.is_empty()
                        || n.len() > 30
                        || !n.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                        || sets[..i].contains(n)
                })
            {
                return bad("tools.toolsets: at most 16 distinct names of lowercase letters and _");
            }
        }
        if let Some(list) = &t.mcp_tools {
            crate::config::validate_mcp_tool_patterns("tools.mcp_tools", list)
                .map_err(PolicyError)?;
        }
        if let Some(wanted) = &t.roots {
            roots = resolve_roots(&global.tools.roots, wanted)?;
            roots_restricted = roots != global.tools.roots;
        }
        if let Some(n) = &t.network {
            network = resolve_network(n)?;
        }
        if let Some(p) = t.packages {
            packages_given = true;
            packages = p;
        }
    }

    // `approve` a besoin d'un registre joignable : la règle du global, appliquée au réseau
    // EFFECTIF du profil. Si le profil n'a pas demandé `approve` lui-même (il l'hérite), on
    // retombe sur `deny` (plus strict) plutôt que de refuser tout le profil.
    if packages == PackagesMode::Approve {
        let mut probe = global.tools.clone();
        probe.network = network.clone();
        probe.packages = packages;
        if let Err(e) = probe_packages(&probe) {
            if packages_given {
                return bad(e);
            }
            packages = PackagesMode::Deny;
        }
    }
    pol.packages = packages;

    let allowed_models = match doc.models.as_ref().and_then(|m| m.allowed.as_ref()) {
        Some(list) => Some(resolve_allowed_models(global, list)?),
        None => None,
    };

    let hooks = match &doc.hooks {
        Some(h) => resolve_hooks(global, h)?,
        None => Default::default(),
    };

    let credentials = match doc.tools.as_ref().and_then(|t| t.credentials.as_ref()) {
        Some(map) => Some(resolve_credentials(map)?),
        None => None,
    };

    Ok(EffectivePolicy {
        approvals: pol,
        roots,
        roots_restricted,
        network,
        overridden: !doc.is_empty(),
        allowed_models,
        hooks,
        credentials,
    })
}

/// `tools.credentials` d'un profil : mêmes règles que celles du global (nom, programme, variables,
/// préfixes), au plus `MAX_CLI_ENTRIES` commandes.
fn resolve_credentials(
    map: &std::collections::BTreeMap<String, crate::config::CliEntry>,
) -> Result<Vec<neo_core::profile_policy::CliDecl>, PolicyError> {
    if map.len() > crate::config::MAX_CLI_ENTRIES {
        return bad(format!(
            "tools.credentials: at most {} commands",
            crate::config::MAX_CLI_ENTRIES
        ));
    }
    let mut out = Vec::with_capacity(map.len());
    for (name, e) in map {
        if !crate::config::valid_ref_name(name) {
            return bad(format!("tools.credentials.{name}: invalid name"));
        }
        crate::config::validate_cli(name, e).map_err(|err| PolicyError(err.to_string()))?;
        out.push(neo_core::profile_policy::CliDecl {
            name: name.clone(),
            program: e.program.clone(),
            env: e.env.clone(),
            allow: e.allow.clone(),
            deny: e.deny.clone(),
            read: e.read.clone(),
            deny_write: e.deny_write.clone(),
            timeout_s: e.timeout_s,
        });
    }
    Ok(out)
}

/// `hooks:` d'un profil : restrictions seulement (voir [`ProfileHooks`]).
fn resolve_hooks(
    global: &Config,
    h: &ProfileHooks,
) -> Result<neo_core::profile_policy::HookLimits, PolicyError> {
    let mut out = neo_core::profile_policy::HookLimits::default();
    if h.informative == Some(false) {
        out.informative = false;
    }
    match h.modify {
        Some(false) => out.allow_modify = false,
        Some(true) if !global.hooks.allow_modify => {
            return bad(
                "hooks.modify: `true` is less strict than the global hooks.allow_modify (false); \
                 a profile can only be as strict or stricter",
            )
        }
        _ => {}
    }
    match h.on_timeout.as_deref() {
        Some("deny") => out.deny_on_timeout = true,
        Some("allow") if !global.hooks.allow_on_timeout() => {
            return bad(
                "hooks.on_timeout: `allow` is less strict than the global `deny`; a profile can \
                 only be as strict or stricter",
            )
        }
        Some("allow") | None => {}
        Some(_) => return bad("hooks.on_timeout must be `allow` or `deny`"),
    }
    if let Some(t) = h.timeout_s {
        if !crate::hooks_config::HOOK_TIMEOUT_RANGE.contains(&t) {
            return bad("hooks.timeout_s must be in 1..=30");
        }
        if t > global.hooks.timeout_s {
            return bad(
                "hooks.timeout_s: longer than the global hooks.timeout_s; a profile can only be \
                 as strict or stricter",
            );
        }
        out.max_timeout_s = Some(t);
    }
    Ok(out)
}

/// `models.allowed` : des alias déclarés au global, sans doublon, au moins un. Le texte exact de
/// l'alias est celui de `models` (pas de casse, pas d'identifiant fournisseur : un identifiant brut
/// n'est pas une façon sûre de désigner un modèle déclaré).
fn resolve_allowed_models(global: &Config, wanted: &[String]) -> Result<Vec<String>, PolicyError> {
    if wanted.is_empty() {
        return bad(
            "models.allowed: the list is empty; name at least one declared model (remove the key \
             to allow them all)",
        );
    }
    if wanted.len() > MAX_ALLOWED_MODELS {
        return bad(format!(
            "models.allowed holds at most {MAX_ALLOWED_MODELS} entries"
        ));
    }
    let declared = global.effective_models();
    let mut out: Vec<String> = Vec::new();
    for w in wanted {
        if !declared.contains_key(w.as_str()) {
            return bad(format!(
                "models.allowed: `{}` is not a model declared in the global config.yaml; a profile \
                 can only keep a subset of the declared models",
                shown(w)
            ));
        }
        if out.contains(w) {
            return bad(format!("models.allowed: duplicate model `{}`", shown(w)));
        }
        out.push(w.clone());
    }
    Ok(out)
}

fn probe_packages(tools: &crate::config::ToolsSettings) -> Result<(), String> {
    use neo_core::netpolicy::{CRATES_HOSTS, NPM_HOSTS, PYPI_HOSTS};
    match tools.network.mode {
        NetMode::Deny => Err(
            "tools.packages: approve needs network access to a package registry \
                              (the profile's tools.network is deny)"
                .into(),
        ),
        NetMode::Allowlist => {
            let known: Vec<&str> = PYPI_HOSTS
                .iter()
                .chain(NPM_HOSTS.iter())
                .chain(CRATES_HOSTS.iter())
                .copied()
                .collect();
            if !tools.network.internal.is_empty()
                || tools
                    .network
                    .rules()
                    .iter()
                    .any(|r| known.contains(&r.host.as_str()))
            {
                Ok(())
            } else {
                Err(
                    "tools.packages: approve needs a package registry in the profile's \
                     tools.network.allow (for instance `@registries`)"
                        .into(),
                )
            }
        }
        NetMode::Open => Ok(()),
    }
}

fn resolve_roots(
    global: &[RootSpec],
    wanted: &[ProfileRoot],
) -> Result<Vec<RootSpec>, PolicyError> {
    if wanted.len() > neo_core::roots::MAX_ROOTS {
        return bad("tools.roots: too many entries");
    }
    let mut out: Vec<RootSpec> = Vec::new();
    for w in wanted {
        let Some(g) = global.iter().find(|g| g.name == w.name) else {
            return bad(format!(
                "tools.roots: `{}` is not a root of the global tools.roots; a profile can only \
                 use a subset of the global roots",
                shown(&w.name)
            ));
        };
        if out.iter().any(|o| o.name == g.name) {
            return bad(format!("tools.roots: duplicate root `{}`", g.name));
        }
        if let Some(p) = &w.path {
            if p != &g.path {
                // Sous-dossier ou autre dossier : jamais accepté, et on ne montre pas de chemin.
                return bad(format!(
                    "tools.roots: the path of root `{}` is not the global one; a root is a whole \
                     global folder (a sub-folder is not a root of its own)",
                    g.name
                ));
            }
        }
        let mode = w.mode.unwrap_or(RootMode::Ro);
        if mode == RootMode::Rw && g.mode == RootMode::Ro {
            return bad(format!(
                "tools.roots: root `{}` is `ro` in the global config; a profile cannot open it \
                 `rw`",
                g.name
            ));
        }
        out.push(RootSpec {
            name: g.name.clone(),
            path: g.path.clone(),
            mode,
        });
    }
    // Même ordre que le global.
    out.sort_by_key(|r| global.iter().position(|g| g.name == r.name));
    Ok(out)
}

/// `tools.network` d'un profil : validé, jamais comparé au global (un profil peut être plus ouvert).
/// Le démon applique SON plafond (`/etc/neo/tools-network`) à ce que le serveur lui envoie.
fn resolve_network(wanted: &NetSettings) -> Result<NetSettings, PolicyError> {
    wanted
        .validate()
        .map_err(|e| PolicyError(format!("tools.network: {e}")))?;
    Ok(wanted.clone())
}
