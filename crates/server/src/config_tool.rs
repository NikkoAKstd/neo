//! `config` : l'agent lit et modifie `config.yaml`.
//!
//! - actions `list`, `get` (sans approbation) et `set`, `unset` (une carte d'approbation à CHAQUE
//!   écriture, jamais mémorisable : ni `session` ni `always`) ;
//! - toute la logique d'édition est dans `neo_store::config_edit` : schéma strict, plancher non
//!   modifiable (`auth`, `server`, `data_dir`, `tools`, `mcp*`, noms de variables de secrets,
//!   endpoints), validation par `Config`, écriture atomique avec `config.yaml.bak` ;
//! - le chemin du fichier est celui du serveur (`home`), jamais un argument ;
//! - rechargement à chaud de `kanban.*` (sauf `dispatch`) et de `cron.approval_timeout_s` /
//!   `cron.retention_days` ; tout le reste : « restart required » dit tel quel dans la réponse ;
//! - jamais dans un run cron, un worker kanban, un enfant de `delegate_task` ni un script
//!   `execute_code` ; enregistré seulement quand les outils sont activés.
//!
//! Journal : une ligne par écriture, avec la clé et les valeurs passées par `redact_value`
//! (exception assumée à la règle « textes fixes » de `log.rs` : ce sont des réglages validés, sans
//! secret, sans caractère de contrôle, coupés à 80 caractères).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use neo_store::config::Config;
use neo_store::config_edit::{
    self, flatten, redact_value, reload_class, EditError, EditOp, Reload,
};
use serde_json::{json, Value};

use crate::cron::CronService;
use crate::kanban::KanbanDispatcher;
use crate::log::Logger;

pub const TOOL_NAME: &str = "config";
const MAX_LIST_ENTRIES: usize = 400;

/// Ce que le serveur sait recharger à chaud, et la config en vigueur.
pub struct LiveReload {
    running: Mutex<Config>,
    kanban: OnceLock<Weak<KanbanDispatcher>>,
    cron: OnceLock<Weak<CronService>>,
}

/// Résultat d'un rechargement.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Applied {
    pub live: Vec<String>,
    pub restart: Vec<String>,
}

impl LiveReload {
    pub fn new(startup: &Config) -> Arc<LiveReload> {
        Arc::new(LiveReload {
            running: Mutex::new(startup.clone()),
            kanban: OnceLock::new(),
            cron: OnceLock::new(),
        })
    }

    pub fn bind_kanban(&self, k: &Arc<KanbanDispatcher>) {
        let _ = self.kanban.set(Arc::downgrade(k));
    }

    pub fn bind_cron(&self, c: &Arc<CronService>) {
        let _ = self.cron.set(Arc::downgrade(c));
    }

    /// La config en vigueur : celle du démarrage plus ce qui a été rechargé à chaud.
    pub fn running(&self) -> Config {
        self.running
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Applique ce qui se recharge à chaud parmi `changed` (chemins de feuilles modifiées),
    /// range le reste dans `restart`.
    pub fn apply(&self, new: &Config, changed: &[String]) -> Applied {
        let mut out = Applied::default();
        let mut run = self.running.lock().unwrap_or_else(|p| p.into_inner());
        let kanban = self.kanban.get().and_then(Weak::upgrade);
        let cron = self.cron.get().and_then(Weak::upgrade);
        let (mut do_kanban, mut do_cron) = (false, false);
        for path in changed {
            let hot = reload_class(path) == Reload::Hot;
            if hot && path.starts_with("kanban.") && kanban.is_some() {
                do_kanban = true;
                out.live.push(path.clone());
            } else if hot && path.starts_with("cron.") && cron.is_some() {
                do_cron = true;
                out.live.push(path.clone());
            } else {
                out.restart.push(path.clone());
            }
        }
        if do_kanban {
            let dispatch = run.kanban.dispatch;
            run.kanban = new.kanban.clone();
            run.kanban.dispatch = dispatch;
            if let Some(k) = &kanban {
                k.apply_settings(&run.kanban);
            }
        }
        if do_cron {
            run.cron.approval_timeout_s = new.cron.approval_timeout_s;
            run.cron.retention_days = new.cron.retention_days;
            if let Some(c) = &cron {
                c.apply_settings(run.cron.approval_timeout_s, run.cron.retention_days);
            }
        }
        out
    }
}

pub struct ConfigTool {
    home: PathBuf,
    live: Arc<LiveReload>,
    log: Logger,
}

impl ConfigTool {
    pub fn new(home: PathBuf, live: Arc<LiveReload>, log: Logger) -> ConfigTool {
        ConfigTool { home, live, log }
    }
}

enum Action {
    List(Option<String>),
    Get(String),
    Write(String, EditOp),
}

fn parse_args(args: &Value) -> Result<Action, String> {
    let s = |k: &str| -> Result<Option<String>, String> {
        match args.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(v)) => Ok(Some(v.clone())),
            Some(_) => Err(format!("invalid arguments: `{k}` must be a string")),
        }
    };
    let action =
        s("action")?.ok_or("invalid arguments: `action` is required (list, get, set, unset)")?;
    match action.as_str() {
        "list" => Ok(Action::List(s("key")?.filter(|k| !k.is_empty()))),
        "get" => Ok(Action::Get(
            s("key")?.ok_or("invalid arguments: `key` is required for get")?,
        )),
        "set" => {
            let key = s("key")?.ok_or("invalid arguments: `key` is required for set")?;
            let value = args.get("value").cloned().ok_or(
                "invalid arguments: `value` is required for set (use unset to remove a key)",
            )?;
            Ok(Action::Write(key, EditOp::Set(value)))
        }
        "unset" => Ok(Action::Write(
            s("key")?.ok_or("invalid arguments: `key` is required for unset")?,
            EditOp::Unset,
        )),
        other => Err(format!(
            "invalid arguments: unknown action {:?} (list, get, set, unset)",
            other.chars().take(20).collect::<String>()
        )),
    }
}

fn err_text(e: &EditError) -> String {
    e.to_string()
}

fn one_line(v: &Value) -> String {
    let t = v.to_string();
    let t: String = t.chars().filter(|c| !c.is_control()).take(80).collect();
    t
}

fn output(v: Value) -> ToolOutput {
    ToolOutput {
        content: v.to_string(),
        truncated: false,
    }
}

fn show(key: &str, v: &Option<Value>) -> Value {
    match v {
        Some(v) => redact_value(key, v),
        None => Value::Null,
    }
}

fn restart_note(restart: &[String]) -> String {
    format!(
        "restart required for: {}. The file is saved but the running server still uses the previous \
         value; ask the user to restart neo-server.",
        restart.join(", ")
    )
}

#[async_trait::async_trait]
impl Tool for ConfigTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": TOOL_NAME,
            "description": "Read and edit the server's own config.yaml. `list` (optionally under a key prefix) and \
                `get` are free. `set` and `unset` ask the user for approval EVERY time and validate against the \
                config schema: unknown keys and invalid values are refused and nothing is written. Keys are plain \
                dotted paths such as `kanban.max_concurrent` (no escapes, no list indexes: set a whole list). \
                PROTECTED, never changeable even with approval (edit the file by hand): everything under `auth.`, \
                `server.`, `tools.`, `mcp.`, `mcp_servers.`, `data_dir`, the names of secret environment variables \
                (`*.api_key_env`) and endpoint URLs (`llm.base_url`, `providers.*.base_url`); they can be read. \
                Secrets never appear. Only `kanban.*` (except `kanban.dispatch`), `cron.approval_timeout_s` and \
                `cron.retention_days` apply immediately; every other change is saved but needs a server restart, and \
                the answer says so.",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["list", "get", "set", "unset"]},
                    "key": {"type": "string", "description": "Dotted key, e.g. `cron.retention_days`. Optional prefix for list."},
                    "value": {"description": "New value for set: a string, number, boolean, list or object matching the key's type."}
                },
                "required": ["action"],
                "additionalProperties": false
            }
        })
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        // List and get never ask. A call that is badly shaped, unknown or protected never gets a card:
        // `call` reports the same error (the checks do not read the file).
        let Ok(Action::Write(key, op)) = parse_args(args) else {
            return None;
        };
        config_edit::check_shape(&key, &op).ok()?;
        let verb = match op {
            EditOp::Set(_) => "set",
            EditOp::Unset => "unset",
        };
        let mut lines = vec![format!("config {verb} {key}")];
        // The card shows the state the write would act on; a refusal that depends on the file
        // (invalid result) is shown too, rather than hidden: the call stays gated either way.
        match config_edit::plan(&self.home, &key, &op) {
            Ok(p) => {
                lines.push(format!("current: {}", one_line(&show(&key, &p.old))));
                match &op {
                    EditOp::Set(_) => lines.push(format!("new: {}", one_line(&show(&key, &p.new)))),
                    EditOp::Unset => lines.push("new: (removed, back to the default)".into()),
                }
                let live = p
                    .changed_paths
                    .iter()
                    .all(|c| reload_class(c) == Reload::Hot);
                if p.changed_paths.is_empty() {
                    lines.push("effect: none (already that value)".into());
                } else if live {
                    lines.push("effect: applied immediately".into());
                } else {
                    lines.push("effect: saved, applied at the next server restart".into());
                }
            }
            Err(e) => lines.push(format!("this will be refused: {e}")),
        }
        if let EditOp::Set(v) = &op {
            lines.push(format!("value sent: {}", one_line(&redact_value(&key, v))));
        }
        Some(ApprovalSpec {
            command: lines.join("\n"),
            description: "Change the server configuration (config.yaml, previous version kept as config.yaml.bak)"
                .into(),
            pattern_key: format!("{TOOL_NAME}:{verb}:{key}"),
            allow_session: false,
            allow_permanent: false,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let action = parse_args(&args)?;
        let home = self.home.clone();
        match action {
            Action::List(prefix) => {
                let running = self.live.running();
                let entries = tokio::task::spawn_blocking(move || {
                    let cfg = Config::load(&home).map_err(|e| format!("config.yaml: {e}"))?;
                    let on_disk = config_edit::list_entries(&cfg, prefix.as_deref())
                        .map_err(|e| err_text(&e))?;
                    let live = flatten(&serde_json::to_value(&running).unwrap_or(Value::Null));
                    Ok::<_, String>((on_disk, live))
                })
                .await
                .map_err(|_| "the config could not be read".to_string())??;
                let (on_disk, live) = entries;
                let total = on_disk.len();
                let rows: Vec<Value> = on_disk
                    .iter()
                    .take(MAX_LIST_ENTRIES)
                    .map(|(k, v)| {
                        let segs: Vec<String> = k.split('.').map(str::to_owned).collect();
                        let mut row = json!({
                            "key": k,
                            "value": redact_value(k, v),
                            "editable": config_edit::floor_reason(&segs).is_none(),
                            "reload": if reload_class(k) == Reload::Hot { "live" } else { "restart" },
                        });
                        if live.get(k) != Some(v) {
                            row["pending_restart"] = json!(true);
                        }
                        row
                    })
                    .collect();
                let mut out = json!({"entries": rows, "count": total});
                if total > MAX_LIST_ENTRIES {
                    out["truncated"] = json!(true);
                    out["note"] = json!("too many entries: list under a key prefix");
                }
                Ok(output(out))
            }
            Action::Get(key) => {
                let running = self.live.running();
                let k2 = key.clone();
                let (value, live) = tokio::task::spawn_blocking(move || {
                    let cfg = Config::load(&home).map_err(|e| format!("config.yaml: {e}"))?;
                    let v = config_edit::get_value(&cfg, &k2).map_err(|e| err_text(&e))?;
                    let l = config_edit::get_value(&running, &k2).map_err(|e| err_text(&e))?;
                    Ok::<_, String>((v, l))
                })
                .await
                .map_err(|_| "the config could not be read".to_string())??;
                let segs = config_edit::parse_key(&key).map_err(|e| err_text(&e))?;
                let mut out = json!({
                    "key": key,
                    "set": value.is_some(),
                    "value": show(&key, &value),
                    "editable": config_edit::floor_reason(&segs).is_none(),
                });
                if live != value {
                    out["running_value"] = show(&key, &live);
                    out["pending_restart"] = json!(true);
                }
                Ok(output(out))
            }
            Action::Write(key, op) => {
                // The shape checks again: `approval` returned no card for a call that fails them.
                config_edit::check_shape(&key, &op).map_err(|e| err_text(&e))?;
                let k2 = key.clone();
                let op2 = op.clone();
                let done =
                    tokio::task::spawn_blocking(move || config_edit::apply(&home, &k2, &op2))
                        .await
                        .map_err(|_| "the config was not changed".to_string())?;
                let o = match done {
                    Ok(o) => o,
                    Err(e) => {
                        self.log.warn(&format!(
                            "config {} {}: refused ({})",
                            if matches!(op, EditOp::Set(_)) {
                                "set"
                            } else {
                                "unset"
                            },
                            one_line(&json!(key)),
                            one_line(&json!(err_text(&e)))
                        ));
                        return Err(err_text(&e));
                    }
                };
                if !o.wrote {
                    return Ok(output(json!({
                        "success": true, "changed": false, "key": key,
                        "message": "No change: config.yaml already says that."
                    })));
                }
                let applied = {
                    let home = self.home.clone();
                    let live = self.live.clone();
                    let changed = o.changed_paths.clone();
                    tokio::task::spawn_blocking(move || {
                        Config::load(&home)
                            .map(|c| live.apply(&c, &changed))
                            .map_err(|e| e.to_string())
                    })
                    .await
                    .map_err(|_| "reload failed".to_string())?
                    .unwrap_or_else(|_| Applied {
                        live: vec![],
                        restart: o.changed_paths.clone(),
                    })
                };
                self.log.info(&format!(
                    "config {} {} by session {}: {} -> {} (live: {}, restart: {})",
                    if matches!(op, EditOp::Set(_)) {
                        "set"
                    } else {
                        "unset"
                    },
                    one_line(&json!(o.key)),
                    ctx.session_id,
                    one_line(&show(&o.key, &o.old)),
                    one_line(&show(&o.key, &o.new)),
                    applied.live.len(),
                    applied.restart.len(),
                ));
                let message = if applied.restart.is_empty() && !applied.live.is_empty() {
                    "Saved and applied immediately. The previous version is in config.yaml.bak."
                        .to_owned()
                } else if applied.live.is_empty() && applied.restart.is_empty() {
                    "Saved (the effective value did not change). The previous version is in config.yaml.bak."
                        .to_owned()
                } else {
                    format!(
                        "Saved to config.yaml (previous version in config.yaml.bak). {}{}",
                        if applied.live.is_empty() {
                            String::new()
                        } else {
                            format!("Applied immediately: {}. ", applied.live.join(", "))
                        },
                        restart_note(&applied.restart)
                    )
                };
                Ok(output(json!({
                    "success": true,
                    "changed": true,
                    "key": o.key,
                    "old": show(&o.key, &o.old),
                    "new": show(&o.key, &o.new),
                    "applied_live": applied.live,
                    "restart_required": applied.restart,
                    "message": message,
                })))
            }
        }
    }
}
