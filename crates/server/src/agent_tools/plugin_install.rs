//! `plugin_install` : l'agent demande l'installation d'un plugin depuis Git, côté SERVEUR (docs/fr/contributing/notes/workspaces.md).
//!
//! Pourquoi un outil : le shell de l'agent tourne dans le bac à sable des outils, qui ne peut ni écrire dans le
//! stock du service ni (c'est voulu) y déposer du code que le service exécutera ensuite ; `neo plugins install`
//! y est refusé. Cet outil tourne dans le serveur (utilisateur `neo`) :
//! - **Ouvert par un humain** : enregistré seulement avec `plugins.install.enabled: true` dans `config.yaml`.
//! - **Carte d'approbation à chaque installation**, sans « session » ni « toujours » : elle montre la source, la
//!   portée et dit que c'est du code. Refusé tel quel aux sous-agents et scripts qui n'ont pas de carte.
//! - **N'active jamais** : l'activation reste à l'humain (`plugins.enabled`, `neo plugins enable` sur l'hôte, ou
//!   l'app). Le plugin arrive désactivé, dans le stock global (`<data_dir>/plugins`).
//! - **Portée** : `profiles` absent = tous les profils ; sinon seuls ces profils voient ses skills
//!   (`plugins/scopes.json`). Un plugin qui apporte des serveurs MCP ne peut pas être restreint (le MCP est
//!   global) : il est retiré et l'installation refusée.
//! - Même installeur et mêmes contrôles que la CLI (clone Git borné, analyse, liste de rappel, refus d'écraser) ;
//!   un verdict `caution` est refusé (pas de question possible), `dangerous` toujours.

use std::path::PathBuf;
use std::sync::Arc;

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use neo_plugins::{
    install_plugin, remove_user_plugin, running_neo_version, InstallEnv, InstallOptions,
    ScanFinding, ScanOutcome, ScanVerdict, TreeScanner,
};
use neo_store::config::Config;
use neo_tools::proxy::display;
use serde_json::{json, Value};

pub const TOOL_NAME: &str = "plugin_install";

const MAX_IDENTIFIER: usize = 300;

pub struct PluginInstallTool {
    config: Arc<Config>,
}

impl PluginInstallTool {
    pub fn new(config: Arc<Config>) -> PluginInstallTool {
        PluginInstallTool { config }
    }

    fn root(&self) -> PathBuf {
        crate::plugins::plugins_root(&self.config.data_dir)
    }
}

/// Le scanner du hub de skills derrière l'interface d'analyse des plugins (comme la CLI).
pub(crate) struct GuardScanner;

impl TreeScanner for GuardScanner {
    fn scan(&self, files: &[(String, Vec<u8>)]) -> ScanOutcome {
        use neo_extensions::skills::guard::{scan_plugin_tree, verdict_of, Verdict};
        let findings = scan_plugin_tree(files);
        let verdict = match verdict_of(&findings) {
            Verdict::Safe => ScanVerdict::Safe,
            Verdict::Caution => ScanVerdict::Caution,
            Verdict::Dangerous => ScanVerdict::Dangerous,
        };
        ScanOutcome {
            verdict,
            findings: findings
                .into_iter()
                .map(|f| ScanFinding {
                    pattern_id: f.pattern_id,
                    severity: f.severity.as_str().into(),
                    file: f.file,
                    line: u32::try_from(f.line).unwrap_or(0),
                    description: f.description,
                })
                .collect(),
        }
    }
}

/// `(identifiant, révision, profils)` validés.
type Parsed = (String, Option<String>, Option<Vec<String>>);

/// `(identifiant, révision, profils)` d'après les arguments, ou le message d'erreur.
fn parse(args: &Value) -> Result<Parsed, String> {
    let id = args
        .get("identifier")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|i| !i.is_empty() && i.len() <= MAX_IDENTIFIER && !i.chars().any(char::is_control))
        .ok_or(
            "invalid arguments: `identifier` must be a Git source (owner/repo[/subdir] or a URL)",
        )?;
    if !id.contains('/') && !id.contains(':') {
        return Err("`identifier` must be a Git source: owner/repo[/subdir] or a Git URL".into());
    }
    let reference = match args.get("ref") {
        None | Some(Value::Null) => None,
        Some(Value::String(r)) => Some(r.trim().to_owned()),
        Some(_) => return Err("invalid arguments: `ref` must be a string".into()),
    };
    let profiles = match args.get("profiles") {
        None | Some(Value::Null) => None,
        Some(Value::Array(a)) => {
            let mut v = Vec::new();
            for p in a {
                let p = p
                    .as_str()
                    .ok_or("invalid arguments: `profiles` holds profile names")?;
                neo_store::profile::validate_profile_name(p)
                    .map_err(|_| format!("invalid profile name `{}`", display(p)))?;
                if !v.iter().any(|x| x == p) {
                    v.push(p.to_owned());
                }
            }
            if v.is_empty() {
                return Err("`profiles` is empty: omit it for all profiles".into());
            }
            Some(v)
        }
        Some(_) => {
            return Err("invalid arguments: `profiles` must be a list of profile names".into())
        }
    };
    Ok((id.to_owned(), reference, profiles))
}

#[async_trait::async_trait]
impl Tool for PluginInstallTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": TOOL_NAME,
            "description": "Install a plugin from Git (owner/repo[/subdir] or a Git URL) in the \
                SERVER's plugin store. The user is asked to approve each installation. The plugin is \
                installed DISABLED: you cannot enable it, the user does (plugins.enabled in config.yaml, \
                `neo plugins enable NAME` on the host, or the app). `profiles` limits which profiles \
                see its skills; omit it for all profiles. Do not use `neo plugins install` in the \
                shell: it is refused there.",
            "parameters": {
                "type": "object",
                "properties": {
                    "identifier": {"type": "string",
                        "description": "Git source, e.g. obra/superpowers/.hermes-plugin."},
                    "ref": {"type": "string",
                        "description": "Optional exact commit (40 hexadecimal characters)."},
                    "profiles": {"type": "array", "items": {"type": "string"},
                        "description": "Profiles that get its skills. Omit: all profiles."}
                },
                "required": ["identifier"],
                "additionalProperties": false
            }
        })
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        let (id, reference, profiles) = parse(args).unwrap_or_else(|_| {
            (
                args.get("identifier")
                    .and_then(Value::as_str)
                    .unwrap_or("?")
                    .chars()
                    .take(120)
                    .collect(),
                None,
                None,
            )
        });
        let scope = match &profiles {
            None => "ALL profiles".to_owned(),
            Some(p) => format!("profiles: {}", p.join(", ")),
        };
        let at = reference
            .map(|r| format!(" at commit {}", r.chars().take(12).collect::<String>()))
            .unwrap_or_default();
        Some(ApprovalSpec {
            command: format!("plugin_install {}{at} ({scope})", display(&id)),
            description: format!(
                "Install the plugin from {}{at} in the server's plugin store, for {scope}. It is \
                 third-party code that the service may run once YOU enable it; it is installed \
                 disabled and an unreviewed source is not checked beyond a security scan.",
                display(&id)
            ),
            pattern_key: format!("plugin_install:{id}"),
            allow_session: false,
            allow_permanent: false,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let (identifier, reference, profiles) = parse(&args)?;
        let plugins_dir = self.root();
        let home = self.config.data_dir.clone();
        let mut opts = InstallOptions::new(identifier);
        opts.reference = reference;
        opts.clone_timeout = std::time::Duration::from_secs(300);
        let scope = profiles.clone();
        let done = tokio::task::spawn_blocking(move || -> Result<String, String> {
            let version = running_neo_version();
            let env = InstallEnv {
                plugins_dir: &plugins_dir,
                neo_version: version,
                scanner: &GuardScanner,
                // Pas de question possible à un humain ici : `caution` est refusé.
                scan_decision: None,
                removal: None,
            };
            let out = install_plugin(&opts, &env).map_err(|e| {
                let mut m = e.message.clone();
                if let Some(scan) = &e.scan {
                    m = format!("Blocked: {m} (security scan: {})", scan.verdict.as_str());
                }
                m
            })?;
            // Ce qui n'est pas par profil n'accepte pas une portée restreinte.
            let has_mcp = out.manifest.get("mcp_servers").is_some_and(|v| {
                v.as_object().is_some_and(|o| !o.is_empty())
                    || v.as_array().is_some_and(|a| !a.is_empty())
            });
            if scope.is_some() && has_mcp {
                let mut diag = neo_plugins::Diagnostics::default();
                let entries = neo_plugins::discover_all_plugins(
                    &neo_plugins::DiscoveryRoots {
                        bundled: None,
                        user: plugins_dir.clone(),
                        project: None,
                    },
                    &mut diag,
                );
                let _ = remove_user_plugin(&home, &plugins_dir, &out.name, &out.target, &entries);
                return Err(format!(
                    "plugin {} declares MCP servers, which are global: it cannot be limited to some \
                     profiles. It was not installed; install it for all profiles (omit `profiles`).",
                    out.name
                ));
            }
            crate::plugins::scope::set(&plugins_dir, &out.name, scope.as_deref()).map_err(|m| {
                format!("plugin {} installed but its scope could not be recorded ({m}); it is visible to all profiles once enabled", out.name)
            })?;
            let where_ = match &scope {
                None => "all profiles".to_owned(),
                Some(p) => format!("profiles {}", p.join(", ")),
            };
            Ok(format!(
                "Installed plugin {} ({}) for {where_}. It is DISABLED: ask the user to enable it \
                 (plugins.enabled in config.yaml, `neo plugins enable {}` on the host, or the app); \
                 it takes effect on a new session.{}",
                out.name,
                out.revision.chars().take(8).collect::<String>(),
                out.name,
                if out.warnings.is_empty() {
                    String::new()
                } else {
                    format!(" Warnings: {}", out.warnings.join("; "))
                }
            ))
        });
        let text = tokio::select! {
            biased;
            () = ctx.cancel.cancelled() => return Err("the installation was interrupted".to_owned()),
            r = done => r.map_err(|_| "the installation was aborted".to_owned())??,
        };
        Ok(ToolOutput {
            content: text,
            truncated: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_checked() {
        assert!(parse(&json!({"identifier": "obra/superpowers/.hermes-plugin"})).is_ok());
        assert!(parse(&json!({"identifier": "catalogname"})).is_err());
        assert!(parse(&json!({"identifier": "a/b", "profiles": []})).is_err());
        assert!(parse(&json!({"identifier": "a/b", "profiles": ["Bad Name"]})).is_err());
        let (_, _, p) =
            parse(&json!({"identifier": "a/b", "profiles": ["coder", "coder"]})).unwrap();
        assert_eq!(p, Some(vec!["coder".to_string()]));
        assert!(parse(&json!({"identifier": "a/b", "ref": 3})).is_err());
    }
}
