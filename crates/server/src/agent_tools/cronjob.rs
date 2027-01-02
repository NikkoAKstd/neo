//! `cronjob_manage` : l'agent gère les jobs planifiés.
//!
//! Actions (liste d'upstream, `tools/cronjob_tools.py`, restreinte à ce que ce serveur sait faire) :
//! `create`, `list`, `get` (alias `describe`), `update`, `pause`, `resume`, `remove`, `run` (alias
//! `trigger`, `run_now`), `runs`. Un job se désigne par son id (12 caractères hexadécimaux) ou par son
//! nom exact quand il est unique.
//!
//! Sécurité :
//! - une CARTE d'approbation par écriture `create`, `update`, `resume`, `remove`, `run`, avec le job
//!   complet (prompt, calendrier, fuseau, modèle, livraison, provenance) ; jamais « session » ni
//!   « toujours ». `pause` n'ouvre pas de carte (elle ne peut qu'arrêter) ;
//! - validation stricte, la même que REST pour le calendrier (`Schedule::parse`) et le fuseau, plus :
//!   modèle = ALIAS déclaré et permis au profil (jamais d'URL, de provider ni de `base_url`),
//!   livraison `local` seulement, prompt borné (`cron.agent.max_prompt_chars`) et passé au contrôle
//!   d'injection de [`super::cron_scan`], au plus `cron.agent.max_jobs` jobs créés par l'agent,
//!   fréquence minimale `cron.agent.min_interval_minutes` pour un job récurrent ;
//! - un job créé par l'agent porte `created_by = agent` et l'id de la session qui l'a créé ;
//! - jamais plus permissif que la session créatrice : un run cron suit la politique GLOBALE
//!   (`approvals.cron_mode`, sans yolo) ; une session dont le profil a une politique propre ne peut
//!   donc pas créer, modifier, reprendre ni lancer un job ;
//! - jamais offert aux runs cron ni aux workers Kanban (`frozen_for_new_session(cron = true)`), refusé
//!   aux enfants de `delegate_task` et aux scripts `execute_code` : un job ne crée pas de jobs ;
//! - journal : l'action, l'id du job et l'id de la session, jamais un nom ni un prompt.

use std::sync::Arc;

use chrono::{DateTime, SecondsFormat, Utc};
use chrono_tz::Tz;
use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use neo_store::config::Config;
use neo_store::{
    CronJob, CronJobPatch, CronJobState, CronOptions, CronRun, CronView, JobOrigin, NewCronJob,
    SessionId, Store, StoreError,
};
use serde_json::{json, Value};

use super::cron_scan::scan_cron_prompt;
use super::AgentLink;
use crate::cron::schedule::{parse_tz, Schedule, ScheduleError};
use crate::cron::scripts::{self, Script};
use crate::cron::{next_from_now, TriggerError};
use crate::log::Logger;
use crate::task_owner::Asker;

pub const TOOL_NAME: &str = "cronjob_manage";
/// Clé interne que `prepare_args` pose (et écrase toujours) : la session qui appelle.
const SESSION_KEY: &str = "__session";
const MAX_NAME_CHARS: usize = 120;
const MAX_LIST_ROWS: usize = 100;
const DEFAULT_RUNS: i64 = 5;
const MAX_RUNS: i64 = 20;
/// Most runs a `repeat` may allow.
const MAX_REPEAT: u64 = 1000;
/// Échéances examinées pour trouver l'écart minimal d'une expression cron.
const GAP_SAMPLES: usize = 12;
const NO_PROMPT: &str = "agent cron jobs require a prompt";

const KNOWN: [&str; 30] = [
    "action",
    "job_id",
    "name",
    "prompt",
    "schedule",
    "deliver",
    "model",
    "timezone",
    "paused",
    "limit",
    "repeat",
    "workdir",
    "workspace",
    "skills",
    "skill",
    "context_from",
    "enabled_toolsets",
    "continuity",
    "failure_deliver",
    "grace_minutes",
    "paused_reason",
    "reason",
    "pinned",
    "attach_to_session",
    "include_disabled",
    "script",
    "no_agent",
    "monitor",
    "wrap_response",
    SESSION_KEY,
];
/// Arguments d'upstream que ce serveur ne sait pas faire : refusés par leur nom, jamais ignorés.
const UNSUPPORTED: [&str; 6] = [
    "provider",
    "base_url",
    "monitor_script",
    "monitor_url",
    "catch_up",
    "session_id",
];

/// Toolsets a job may restrict its runs to (upstream's names), and the tools each keeps. A run
/// never gets a tool its profile's cron tool list lacks: this only REMOVES. `mcp` keeps the MCP
/// tools of the profile.
pub const TOOLSETS: [(&str, &[&str]); 14] = [
    (
        "file",
        &[
            "read_file",
            "list_dir",
            "search_files",
            "code_intel",
            "write_file",
            "patch_file",
            "checkpoint",
        ],
    ),
    ("terminal", &["shell_exec", "process"]),
    ("web", &["web_search", "web_extract", "web_fetch"]),
    ("browser", &["browser"]),
    ("computer", &["computer"]),
    ("search", &["web_search"]),
    (
        "skills",
        &["skills_list", "skill_view", "skill_manage", "skill_create"],
    ),
    ("memory", &["memory"]),
    ("session_search", &["session_search"]),
    ("vision", &["vision_analyze"]),
    ("image_gen", &["image_generate"]),
    ("video_gen", &["video_generate"]),
    ("code_execution", &["execute_code"]),
    ("mcp", &[]),
];

/// The tool names a restricted run keeps, from the toolsets it names.
pub fn toolset_tools(sets: &[String]) -> Vec<&'static str> {
    TOOLSETS
        .iter()
        .filter(|(n, _)| sets.iter().any(|s| s == n))
        .flat_map(|(_, t)| t.iter().copied())
        .collect()
}

pub struct CronJobTool {
    store: Store,
    link: Arc<AgentLink>,
    config: Arc<Config>,
    log: Logger,
}

impl CronJobTool {
    pub fn new(
        store: Store,
        link: Arc<AgentLink>,
        config: Arc<Config>,
        log: Logger,
    ) -> CronJobTool {
        CronJobTool {
            store,
            link,
            config,
            log,
        }
    }
}

// ------------------------------------------------------------------ calendrier

/// Le calendrier tel que REST le valide : la chaîne normalisée et la première échéance après `now`,
/// avec le calendrier lu. Le refus est le texte d'upstream (`ScheduleError::Invalid`).
pub fn parse_schedule(
    input: &str,
    tz: &str,
    now: DateTime<Utc>,
) -> Result<(Schedule, String, i64), String> {
    let invalid = || ScheduleError::Invalid(input.to_owned()).to_string();
    let s = Schedule::parse(input, tz, now).map_err(|e| match e {
        ScheduleError::UnknownTimezone(_) => e.to_string(),
        _ => invalid(),
    })?;
    let zone = parse_tz(tz).map_err(|e| e.to_string())?;
    let next = s.next_after(zone, now).map_err(|_| invalid())?;
    let normalized = s.normalized();
    Ok((s, normalized, next.timestamp_millis()))
}

/// Écart minimal, en minutes, entre deux exécutions successives d'un calendrier RÉCURRENT ; `None`
/// pour un job ponctuel (sans limite de fréquence).
pub fn min_gap_minutes(s: &Schedule, tz: Tz, now: DateTime<Utc>) -> Option<i64> {
    match s {
        Schedule::Once { .. } | Schedule::Webhook => None,
        Schedule::Interval { minutes } => Some(i64::try_from(*minutes).unwrap_or(i64::MAX)),
        Schedule::Cron { .. } => {
            let mut prev = s.next_after(tz, now).ok()?;
            let mut min = i64::MAX;
            for _ in 0..GAP_SAMPLES {
                let Ok(next) = s.next_after(tz, prev) else {
                    break;
                };
                min = min.min((next - prev).num_minutes());
                prev = next;
            }
            (min != i64::MAX).then_some(min)
        }
    }
}

// ------------------------------------------------------------------ arguments

fn text(a: &Value, k: &str) -> Result<Option<String>, String> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("invalid arguments: `{k}` must be a string")),
    }
}

fn clean_one_line(what: &str, s: &str, max: usize) -> Result<String, String> {
    let t = s.trim();
    if t.chars().count() > max {
        return Err(format!("{what} is too long (at most {max} characters)"));
    }
    if t.chars().any(|c| c.is_control()) {
        return Err(format!(
            "{what} must be one line without control characters"
        ));
    }
    Ok(t.to_owned())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    Create,
    List,
    Get,
    Update,
    Pause,
    Resume,
    Remove,
    Run,
    Cancel,
    Runs,
}

fn action_of(a: &Value) -> Result<Action, String> {
    let raw = text(a, "action")?
        .ok_or("invalid arguments: `action` is required (create, list, get, update, pause, resume, remove, run, cancel, runs)")?;
    Ok(match raw.trim().to_ascii_lowercase().as_str() {
        "create" => Action::Create,
        "list" => Action::List,
        "get" | "describe" => Action::Get,
        "update" => Action::Update,
        "pause" => Action::Pause,
        "resume" => Action::Resume,
        "remove" | "delete" => Action::Remove,
        "run" | "run_now" | "trigger" => Action::Run,
        "runs" => Action::Runs,
        "cancel" | "stop" => Action::Cancel,
        other => {
            return Err(format!(
                "Unknown cron action '{}'. Use: create, list, get, update, pause, resume, remove, run, cancel, runs",
                other.chars().take(20).collect::<String>()
            ))
        }
    })
}

fn check_keys(a: &Value) -> Result<(), String> {
    let Some(obj) = a.as_object() else {
        return Err("invalid arguments: the arguments must be a JSON object".into());
    };
    for (k, v) in obj {
        if k == "wrap_response" {
            // Upstream's tri-state (`on`, `off`, `inherit`, or a boolean). The label of a delivered
            // reply is provenance: a reply of an unattended run, written into a conversation as a
            // message, stays recognisable. `on` and `inherit` are what this server always does.
            let off = matches!(
                v.as_str().map(|s| s.trim().to_ascii_lowercase()).as_deref(),
                Some("off" | "false")
            ) || v == &Value::Bool(false);
            if off {
                return Err(
                    "`wrap_response: off` is not supported: a delivered reply always carries its \
                     « Scheduled job » label (the conversation reads it as a message, and the reply of \
                     an unattended run must stay recognisable); `on` and `inherit` are accepted"
                        .into(),
                );
            }
            continue;
        }
        if UNSUPPORTED.contains(&k.as_str()) {
            return Err(format!(
                "`{k}` is not supported by this server (jobs are agent prompts delivered to `local`, `origin` or `new`; \
                 no provider or endpoint choice, no free-form scripts: `script`, `no_agent` and `monitor` only \
                 name a file a person put in the cron-scripts folder)"
            ));
        }
        if !KNOWN.contains(&k.as_str()) {
            return Err(format!(
                "invalid arguments: unknown argument `{}`",
                k.chars().take(40).collect::<String>()
            ));
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ plan

/// Ce qu'un appel valide fera (calculé sans rien écrire : sert la carte et l'exécution). De courte
/// durée, un par appel : la taille des variantes n'a pas d'importance.
#[allow(clippy::large_enum_variant)]
enum Plan {
    List,
    Get(CronJob),
    Runs(CronJob, i64),
    /// Stops the live run of a job.
    Cancel(CronJob),
    Create {
        new: NewCronJob,
        paused: bool,
        schedule_display: String,
        options: CronOptions,
        /// The scripts the options name, as loaded now (shown on the card).
        scripts: Vec<Script>,
    },
    Update {
        job: CronJob,
        patch: CronJobPatch,
        /// The job's options after the update, when the call changes any.
        options: Option<CronOptions>,
        scripts: Vec<Script>,
        /// `(champ, ancienne valeur, nouvelle valeur)` pour la carte.
        changes: Vec<(&'static str, String, String)>,
    },
    Pause(CronJob, Option<String>),
    Resume(CronJob),
    Remove(CronJob),
    Run(CronJob),
}

/// Ce que le serveur sait de la session qui appelle.
struct Caller {
    session: String,
    /// Profil de la session ; `None` : session inconnue.
    profile: String,
    /// Modèles permis à la session (`None` : tous).
    allowed_models: Option<Vec<String>>,
    /// Une politique de profil propre s'applique (un run cron suivrait la politique GLOBALE).
    overridden: bool,
}

impl CronJobTool {
    fn caller_of(&self, view: &CronView, session: &str) -> Result<Caller, String> {
        let Some((profile, source)) = view.session.clone() else {
            return Err("the calling session could not be read".into());
        };
        if matches!(source.as_str(), "cron" | "kanban") {
            return Err(
                "a cron run or a Kanban worker cannot manage scheduled jobs (a job never creates jobs)"
                    .into(),
            );
        }
        let (allowed_models, overridden) = match self.link.layer() {
            Some(layer) => {
                let p = layer.interaction.policies().effective(session);
                (p.allowed_models.clone(), p.overridden)
            }
            None => (None, false),
        };
        Ok(Caller {
            session: session.to_owned(),
            profile,
            allowed_models,
            overridden,
        })
    }

    /// Le job que `reference` désigne : id exact, sinon nom exact (insensible à la casse) s'il est unique.
    fn resolve(jobs: &[CronJob], reference: &str) -> Result<CronJob, String> {
        let r = reference.trim();
        if r.is_empty() {
            return Err("job_id is required (use action=list to find ids)".into());
        }
        if let Some(j) = jobs.iter().find(|j| j.id == r) {
            return Ok(j.clone());
        }
        let named: Vec<&CronJob> = jobs
            .iter()
            .filter(|j| j.name.trim().eq_ignore_ascii_case(r))
            .collect();
        match named.as_slice() {
            [one] => Ok((*one).clone()),
            [] => Err(format!(
                "Job with ID or name '{}' not found. Use action=list to inspect jobs.",
                r.chars().take(60).collect::<String>()
            )),
            many => Err(format!(
                "'{}' names {} jobs ({}); use the job id",
                r.chars().take(60).collect::<String>(),
                many.len(),
                many.iter()
                    .map(|j| j.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// Le modèle demandé : un alias déclaré et permis à la session. Jamais une URL ni un identifiant libre.
    fn model_alias(&self, caller: &Caller, want: &str) -> Result<Option<String>, String> {
        let want = want.trim();
        if want.is_empty() {
            return Ok(None);
        }
        let alias = if self.config.effective_models().contains_key(want) {
            self.config.require_background(want)?;
            want.to_owned()
        } else {
            return Err(format!(
                "model `{}` is not a model declared in config.yaml: give one of the declared aliases \
                 ({}); a URL or a provider is never accepted",
                want.chars().take(40).collect::<String>(),
                self.config
                    .effective_models()
                    .keys()
                    .take(12)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        };
        if !crate::aux_model::model_allowed(&self.config, caller.allowed_models.as_deref(), &alias)
        {
            return Err(format!(
                "model `{alias}` is not allowed for this session's profile (models.allowed)"
            ));
        }
        Ok(Some(alias))
    }

    /// `pinned` (upstream: lock the CURRENT model on the job): the alias of the calling session's
    /// model, which must be a declared alias allowed to the session. `Some(None)`: released.
    fn pinned_model(
        &self,
        view: &CronView,
        caller: &Caller,
        args: &Value,
    ) -> Result<Option<Option<String>>, String> {
        match args.get("pinned") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(false)) => Ok(Some(None)),
            Some(Value::Bool(true)) => {
                if args.get("model").is_some_and(|v| !v.is_null()) {
                    return Err("give `model` or `pinned`, not both".into());
                }
                let m = view
                    .session_model
                    .as_deref()
                    .ok_or("the model of this session is unknown: name an alias with `model`")?;
                // The session records the model it runs with (an alias, or the model id behind one).
                let models = self.config.effective_models();
                let alias = if models.contains_key(m) {
                    m.to_owned()
                } else {
                    models
                        .iter()
                        .filter(|(_, e)| e.model == m)
                        .map(|(a, _)| a.clone())
                        .min()
                        .ok_or(
                            "this session's model is not a declared alias: name one with `model`",
                        )?
                };
                self.model_alias(caller, &alias)
                    .map_err(|e| format!("this session's model cannot be pinned: {e}"))
                    .map(Some)
            }
            Some(_) => Err("invalid arguments: `pinned` must be a boolean".into()),
        }
    }

    /// `attach_to_session`: true delivers into the conversation that created the job.
    fn attach_deliver(args: &Value) -> Result<Option<&'static str>, String> {
        match args.get("attach_to_session") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(true)) => Ok(Some("origin")),
            Some(Value::Bool(false)) => Ok(Some("local")),
            Some(_) => Err("invalid arguments: `attach_to_session` must be a boolean".into()),
        }
    }

    fn check_prompt(&self, prompt: &str) -> Result<String, String> {
        let p = prompt.trim();
        if p.is_empty() {
            return Err(NO_PROMPT.into());
        }
        let max = self.config.cron.agent.max_prompt_chars;
        if p.chars().count() > max {
            return Err(format!(
                "the prompt is too long: {} characters, at most {max} (cron.agent.max_prompt_chars)",
                p.chars().count()
            ));
        }
        if p.contains('\0') {
            return Err("the prompt contains a NUL character".into());
        }
        scan_cron_prompt(p)?;
        Ok(p.to_owned())
    }

    /// `local` (default), `origin` (the conversation that created the job) or `new` (a new
    /// conversation in the same folder). `has_origin`: the job has a conversation to report to.
    fn check_deliver(&self, d: &str, has_origin: bool) -> Result<String, String> {
        let d = d.trim().to_ascii_lowercase();
        match d.as_str() {
            "" | "local" => Ok("local".into()),
            "origin" if has_origin => Ok(d),
            "origin" => Err("this job has no origin conversation: use `new` or `local`".into()),
            "new" => Ok(d),
            _ if d.starts_with("slack") => Err(
                "only a person sends a result to Slack: create the job with `local`, then ask them to choose \
                 Slack on the scheduled tasks page, under \"Where to send the result\""
                    .into(),
            ),
            _ => Err(format!(
                "delivery target `{}` is not supported: use `local` (keep the result in the run's \
                 session), `origin` (post it in the conversation that created the job) or `new` \
                 (open a new conversation in the same folder)",
                d.chars().take(40).collect::<String>()
            )),
        }
    }

    /// Ce que cette valeur de calendrier donne pour la session, ou le refus. Applique la fréquence minimale.
    fn check_schedule(
        &self,
        input: &str,
        tz: &str,
        now: DateTime<Utc>,
    ) -> Result<(String, i64, String), String> {
        let (s, normalized, next) = parse_schedule(input, tz, now)?;
        let zone = parse_tz(tz).map_err(|e| e.to_string())?;
        let min = i64::from(self.config.cron.agent.min_interval_minutes);
        if let Some(gap) = min_gap_minutes(&s, zone, now) {
            if gap < min {
                return Err(format!(
                    "this schedule runs every {gap} minute(s); jobs created by the agent run at most \
                     once every {min} minutes (cron.agent.min_interval_minutes). Use a longer interval \
                     or a one-shot schedule."
                ));
            }
        }
        let display = s.to_json()["display"]
            .as_str()
            .unwrap_or(&normalized)
            .to_owned();
        Ok((normalized, next, display))
    }

    /// The options of upstream's cron that this server supports (`repeat`, `workdir`, `skills`,
    /// `context_from`), validated and merged over `base`; `None` when the call names none.
    /// `self_id`: the job being updated (it cannot be its own source).
    fn options_of(
        &self,
        args: &Value,
        jobs: &[CronJob],
        base: &CronOptions,
        self_id: Option<&str>,
        has_origin: bool,
        loaded: &mut Vec<Script>,
    ) -> Result<Option<CronOptions>, String> {
        let named = |k: &str| args.get(k).is_some();
        if ![
            "repeat",
            "workdir",
            "workspace",
            "skills",
            "skill",
            "context_from",
            "enabled_toolsets",
            "continuity",
            "failure_deliver",
            "grace_minutes",
            "script",
            "no_agent",
            "monitor",
        ]
        .iter()
        .any(|k| named(k))
        {
            return Ok(None);
        }
        let mut o = base.clone();
        let list = |k: &str| -> Result<Option<Vec<String>>, String> {
            match args.get(k) {
                None => Ok(None),
                Some(Value::Null) => Ok(Some(Vec::new())),
                Some(Value::String(s)) => Ok(Some(vec![s.trim().to_owned()])),
                Some(Value::Array(a)) => a
                    .iter()
                    .map(|v| {
                        v.as_str().map(|s| s.trim().to_owned()).ok_or_else(|| {
                            format!("invalid arguments: `{k}` must be a list of strings")
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map(Some),
                Some(_) => Err(format!(
                    "invalid arguments: `{k}` must be a list of strings"
                )),
            }
        };
        match args.get("repeat") {
            None => {}
            Some(Value::Null) => {
                o.repeat_times = None;
                o.repeat_done = 0;
            }
            Some(v) => {
                let n = v
                    .as_u64()
                    .filter(|n| (1..=MAX_REPEAT).contains(n))
                    .ok_or(format!(
                        "invalid arguments: `repeat` must be a whole number from 1 to {MAX_REPEAT} (the job completes after that many runs)"
                    ))?;
                o.repeat_times = Some(n as u32);
                o.repeat_done = 0;
            }
        }
        match args.get("workdir") {
            None => {}
            Some(Value::Null) => o.workdir = None,
            Some(Value::String(w)) => {
                let w = w.trim();
                let bad = w.is_empty()
                    || w.len() > 256
                    || !w.starts_with('@')
                    || w.chars().any(char::is_control)
                    || w.split('/').any(|c| c == "..");
                if bad {
                    return Err(
                        "invalid arguments: `workdir` is `@name` or `@name/subfolder` of a host folder declared in tools.roots"
                            .into(),
                    );
                }
                // Only a folder of a root the server really offers (the run's own permissions
                // still decide what it may do there).
                let declared = self
                    .link
                    .layer()
                    .is_some_and(|l| l.roots.designate(w).is_some());
                if !declared {
                    return Err(
                        "`workdir` does not name a host folder declared in tools.roots".into(),
                    );
                }
                o.workdir = Some(w.to_owned());
            }
            Some(_) => return Err("invalid arguments: `workdir` must be a string".into()),
        }
        match args.get("workspace") {
            None => {}
            Some(Value::Null) => o.workspace = None,
            Some(Value::String(w)) if w.trim().is_empty() => o.workspace = None,
            Some(Value::String(w)) => {
                // Only the NAME is checked here; the run checks that the profile is in it (a workspace can
                // change between the creation and the run).
                neo_store::shared_workspaces::validate_name(w.trim()).map_err(|_| {
                    "invalid arguments: `workspace` is the name of a shared workspace (a-z, 0-9, _ and -)"
                        .to_owned()
                })?;
                o.workspace = Some(w.trim().to_owned());
            }
            Some(_) => return Err("invalid arguments: `workspace` must be a string".into()),
        }
        let skills = match (list("skills")?, list("skill")?) {
            (Some(a), Some(b)) => Some([a, b].concat()),
            (a, b) => a.or(b),
        };
        if let Some(sk) = skills {
            if sk.len() > neo_store::MAX_OPTION_ITEMS
                || sk.iter().any(|n| !neo_extensions::skills::valid_name(n))
            {
                return Err(format!(
                    "invalid arguments: `skills` takes at most {} valid skill names",
                    neo_store::MAX_OPTION_ITEMS
                ));
            }
            o.skills = sk;
        }
        if let Some(refs) = list("context_from")? {
            let mut ids = Vec::new();
            for r in refs {
                let j = Self::resolve(jobs, &r)?;
                if Some(j.id.as_str()) == self_id {
                    return Err("a job cannot take its own output as context".into());
                }
                if !ids.contains(&j.id) {
                    ids.push(j.id);
                }
            }
            if ids.len() > neo_store::MAX_OPTION_ITEMS {
                return Err(format!(
                    "invalid arguments: `context_from` takes at most {} jobs",
                    neo_store::MAX_OPTION_ITEMS
                ));
            }
            o.context_from = ids;
        }
        if let Some(sets) = list("enabled_toolsets")? {
            let known: Vec<&str> = TOOLSETS.iter().map(|(n, _)| *n).collect();
            if let Some(bad) = sets.iter().find(|n| !known.contains(&n.as_str())) {
                return Err(format!(
                    "unknown toolset `{}`: use {}",
                    bad.chars().take(30).collect::<String>(),
                    known.join(", ")
                ));
            }
            let mut sets = sets;
            sets.dedup();
            o.enabled_toolsets = sets;
        }
        match args.get("continuity") {
            None => {}
            Some(Value::Null) => o.continuity = false,
            Some(Value::Bool(b)) => o.continuity = *b,
            Some(_) => return Err("invalid arguments: `continuity` must be a boolean".into()),
        }
        match args.get("failure_deliver") {
            None => {}
            Some(Value::Null) => o.failure_deliver = None,
            Some(Value::String(d)) => {
                o.failure_deliver = if d.trim().is_empty() {
                    None
                } else {
                    // `local` = send no failure notice; the others need what `deliver` needs.
                    Some(self.check_deliver(d, has_origin)?)
                };
            }
            Some(_) => return Err("invalid arguments: `failure_deliver` must be a string".into()),
        }
        match args.get("grace_minutes") {
            None => {}
            Some(Value::Null) => o.grace_minutes = None,
            Some(v) => {
                let n = v.as_u64().filter(|n| (1..=1440).contains(n)).ok_or(
                    "invalid arguments: `grace_minutes` must be a whole number from 1 to 1440 (how late a missed occurrence may still run)",
                )?;
                o.grace_minutes = Some(n as u32);
            }
        }
        // `script`, `no_agent`, `monitor`: NAMES of files a person put in the cron-scripts folder.
        // The hash of what was read is pinned with the name (`name#hash`): the card shows that
        // content, and the run refuses a file that changed since.
        let wants_script = ["script", "no_agent", "monitor"].iter().any(|k| {
            args.get(*k)
                .is_some_and(|v| !v.is_null() && *v != Value::Bool(false) && *v != json!(""))
        });
        if wants_script && !self.config.cron.agent.scripts {
            return Err("scripts are disabled on this server (cron.agent.scripts)".into());
        }
        let pin = |name: &str, loaded: &mut Vec<Script>| pin_script(&self.config, name, loaded);
        match args.get("script") {
            None => {}
            Some(Value::Null) => o.script = None,
            Some(Value::String(n)) if n.trim().is_empty() => o.script = None,
            Some(Value::String(n)) => o.script = Some(pin(n.trim(), loaded)?),
            Some(_) => return Err("invalid arguments: `script` must be a file name".into()),
        }
        match args.get("monitor") {
            None => {}
            Some(Value::Null) => o.monitor = None,
            Some(Value::String(n)) if n.trim().is_empty() => o.monitor = None,
            Some(Value::String(n)) if n.contains("://") => return Err(
                "a monitor is a script name: URL monitors are not supported (a person can write \
                     a script that fetches the page)"
                    .into(),
            ),
            Some(Value::String(n)) => {
                o.monitor = Some(pin(n.trim(), loaded)?);
                o.monitor_hash = None;
            }
            Some(_) => return Err("invalid arguments: `monitor` must be a script name".into()),
        }
        match args.get("no_agent") {
            None => {}
            Some(Value::Null) => o.no_agent = false,
            Some(Value::Bool(b)) => o.no_agent = *b,
            Some(_) => return Err("invalid arguments: `no_agent` must be a boolean".into()),
        }
        if o.no_agent && o.script.is_none() {
            return Err("`no_agent` needs a `script`: the run is that script alone".into());
        }
        Ok(Some(o))
    }

    /// Valide l'appel et dit ce qu'il fera. N'écrit rien. `view` : ce que le serveur sait de la session et des jobs.
    fn plan(
        &self,
        view: &CronView,
        args: &Value,
        now: DateTime<Utc>,
    ) -> Result<(Action, Caller, Plan), String> {
        check_keys(args)?;
        let action = action_of(args)?;
        let session = args
            .get(SESSION_KEY)
            .and_then(Value::as_str)
            .ok_or("internal error: the calling session is unknown")?
            .to_owned();
        let caller = self.caller_of(view, &session)?;
        let write = matches!(
            action,
            Action::Create | Action::Update | Action::Resume | Action::Remove | Action::Run
        );
        // A run follows the permissions of ITS JOB'S PROFILE (resolved when it starts). A job born in
        // a named profile therefore runs under the permissions of the session that created it; only
        // the `default` profile runs under the global ones, which a session with its own policy must
        // not use to loosen itself.
        if write && caller.overridden && caller.profile == neo_store::profile::DEFAULT_PROFILE {
            return Err(
                "this session runs under its own permissions: a scheduled run of the default profile follows \
                 the global approval policy, which may be looser, so jobs cannot be created, changed, \
                 resumed or run from here"
                    .into(),
            );
        }
        // A session with its own permissions acts only on the jobs of its own profile: a job of
        // another profile runs under that profile's permissions, not its own.
        let own_job = |j: CronJob| -> Result<CronJob, String> {
            if caller.overridden && j.profile != caller.profile {
                return Err(format!(
                    "this job belongs to profile `{}`: its runs follow that profile's permissions, not yours",
                    j.profile
                ));
            }
            Ok(j)
        };
        let job = |args: &Value| -> Result<CronJob, String> {
            let r = text(args, "job_id")?.ok_or(format!(
                "job_id is required for action '{}'",
                match action {
                    Action::Get => "get",
                    Action::Update => "update",
                    Action::Pause => "pause",
                    Action::Resume => "resume",
                    Action::Remove => "remove",
                    Action::Run => "run",
                    Action::Cancel => "cancel",
                    _ => "runs",
                }
            ))?;
            Self::resolve(&view.jobs, &r)
        };
        let plan = match action {
            Action::List => Plan::List,
            Action::Get => Plan::Get(job(args)?),
            Action::Runs => {
                let n = args
                    .get("limit")
                    .and_then(Value::as_i64)
                    .unwrap_or(DEFAULT_RUNS)
                    .clamp(1, MAX_RUNS);
                Plan::Runs(job(args)?, n)
            }
            Action::Pause => {
                let reason = match text(args, "reason")?.or(text(args, "paused_reason")?) {
                    Some(r) => Some(clean_one_line("reason", &r, MAX_NAME_CHARS)?),
                    None => None,
                };
                Plan::Pause(job(args)?, reason)
            }
            Action::Resume => {
                let j = own_job(job(args)?)?;
                // Refused before any card: a one-shot whose time has passed has nothing left to run.
                if j.state != CronJobState::Completed && next_from_now(&j).is_none() {
                    return Err("the job's schedule has no next run".into());
                }
                Plan::Resume(j)
            }
            Action::Remove => Plan::Remove(own_job(job(args)?)?),
            Action::Run => Plan::Run(own_job(job(args)?)?),
            Action::Cancel => Plan::Cancel(own_job(job(args)?)?),
            Action::Create => {
                let cfg = &self.config.cron.agent;
                let mine = view.jobs.iter().filter(|j| j.created_by == "agent").count();
                if mine >= cfg.max_jobs as usize {
                    return Err(format!(
                        "limit reached: {mine} jobs created by the agent already exist (at most {}: \
                         cron.agent.max_jobs). Remove or update one instead.",
                        cfg.max_jobs
                    ));
                }
                let schedule = text(args, "schedule")?
                    .filter(|s| !s.trim().is_empty())
                    .ok_or("schedule is required for create")?;
                let prompt = self.check_prompt(&text(args, "prompt")?.unwrap_or_default())?;
                let tz = match text(args, "timezone")?.filter(|t| !t.trim().is_empty()) {
                    Some(t) => {
                        let t = t.trim().to_owned();
                        parse_tz(&t).map_err(|e| e.to_string())?;
                        t
                    }
                    None => self
                        .link
                        .cron()
                        .map(|c| c.timezone().to_owned())
                        .unwrap_or_else(|| "UTC".to_owned()),
                };
                let (normalized, next, display) = self.check_schedule(&schedule, &tz, now)?;
                let name = match text(args, "name")?.filter(|n| !n.trim().is_empty()) {
                    Some(n) => clean_one_line("name", &n, MAX_NAME_CHARS)?,
                    None => crate::methods::auto_title(&prompt)
                        .unwrap_or_else(|| "cron job".to_owned())
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect(),
                };
                let model = match (
                    self.pinned_model(view, &caller, args)?,
                    text(args, "model")?,
                ) {
                    (Some(pin), _) => pin,
                    (None, Some(m)) => self.model_alias(&caller, &m)?,
                    (None, None) => None,
                };
                let deliver = match (text(args, "deliver")?, Self::attach_deliver(args)?) {
                    (Some(d), Some(_)) if !d.trim().is_empty() => {
                        return Err("give `deliver` or `attach_to_session`, not both".into())
                    }
                    (_, Some(a)) => a.to_owned(),
                    (d, None) => self.check_deliver(&d.unwrap_or_default(), true)?,
                };
                let paused = match args.get("paused") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(b)) => *b,
                    Some(_) => return Err("invalid arguments: `paused` must be a boolean".into()),
                };
                let mut scripts = Vec::new();
                let mut options = self
                    .options_of(
                        args,
                        &view.jobs,
                        &CronOptions::default(),
                        None,
                        true,
                        &mut scripts,
                    )?
                    .unwrap_or_default();
                if let Some(r) = text(args, "paused_reason")? {
                    if !paused {
                        return Err("`paused_reason` needs `paused: true`".into());
                    }
                    options.paused_reason =
                        Some(clean_one_line("paused_reason", &r, MAX_NAME_CHARS)?);
                }
                Plan::Create {
                    options,
                    scripts,
                    new: NewCronJob {
                        name,
                        prompt,
                        schedule: normalized,
                        timezone: tz,
                        deliver,
                        model,
                        provider: None,
                        base_url: None,
                        next_run_at: Some(next),
                    },
                    paused,
                    schedule_display: display,
                }
            }
            Action::Update => {
                let job = own_job(job(args)?)?;
                let mut patch = CronJobPatch::default();
                let mut changes = Vec::new();
                if let Some(s) = text(args, "schedule")?.filter(|s| !s.trim().is_empty()) {
                    let (normalized, next, display) =
                        self.check_schedule(&s, &job.timezone, now)?;
                    changes.push(("schedule", job.schedule.clone(), display));
                    patch.schedule = Some(normalized);
                    patch.next_run_at = Some(Some(next));
                }
                // What such a task sends, and where, is a person's choice (#176).
                let touched = ["prompt", "deliver", "attach_to_session"]
                    .iter()
                    .any(|k| args.get(*k).is_some_and(|v| !v.is_null()));
                if touched && crate::chat::out::is_chat(&job.deliver) {
                    return Err(
                        "this job writes to Slack: only a person changes its prompt or where it \
                                sends, in the web interface"
                            .into(),
                    );
                }
                if args.get("prompt").is_some_and(|v| !v.is_null()) {
                    let p = self.check_prompt(&text(args, "prompt")?.unwrap_or_default())?;
                    changes.push(("prompt", job.prompt.clone(), p.clone()));
                    patch.prompt = Some(p);
                }
                if let Some(n) = text(args, "name")?.filter(|n| !n.trim().is_empty()) {
                    let n = clean_one_line("name", &n, MAX_NAME_CHARS)?;
                    changes.push(("name", job.name.clone(), n.clone()));
                    patch.name = Some(n);
                }
                let attach = Self::attach_deliver(args)?;
                if attach.is_some() && text(args, "deliver")?.is_some_and(|d| !d.trim().is_empty())
                {
                    return Err("give `deliver` or `attach_to_session`, not both".into());
                }
                let wanted = match (text(args, "deliver")?, attach) {
                    (_, Some(a)) => Some(a.to_owned()),
                    (d, None) => d,
                };
                if let Some(d) = wanted {
                    let d = self.check_deliver(&d, job.origin_session.is_some())?;
                    changes.push(("deliver", job.deliver.clone(), d.clone()));
                    patch.deliver = Some(d);
                }
                if let Some(pin) = self.pinned_model(view, &caller, args)? {
                    changes.push((
                        "model",
                        job.model.clone().unwrap_or_else(|| "(default)".into()),
                        pin.clone().unwrap_or_else(|| "(default)".into()),
                    ));
                    patch.model = Some(pin);
                } else if args.get("model").is_some() {
                    // `null` or an empty text clears the job's own model; a name must be a declared alias.
                    let m = match text(args, "model")? {
                        Some(m) => self.model_alias(&caller, &m)?,
                        None => None,
                    };
                    changes.push((
                        "model",
                        job.model.clone().unwrap_or_else(|| "(default)".into()),
                        m.clone().unwrap_or_else(|| "(default)".into()),
                    ));
                    patch.model = Some(m);
                }
                let before = self
                    .store
                    .cron_options_blocking(&job.id)
                    .map_err(|_| "the scheduled jobs could not be read".to_owned())?;
                let mut scripts = Vec::new();
                let options = self.options_of(
                    args,
                    &view.jobs,
                    &before,
                    Some(&job.id),
                    job.origin_session.is_some(),
                    &mut scripts,
                )?;
                if let Some(o) = &options {
                    changes.push(("options", describe_options(&before), describe_options(o)));
                }
                if args.get("timezone").is_some_and(|v| !v.is_null()) {
                    return Err(
                        "the time zone of a job cannot be changed: remove it and create it again"
                            .into(),
                    );
                }
                if args.get("paused").is_some_and(|v| !v.is_null()) {
                    return Err("use the actions pause and resume to stop or restart a job".into());
                }
                if changes.is_empty() {
                    return Err("No updates provided.".into());
                }
                Plan::Update {
                    job,
                    patch,
                    options,
                    scripts,
                    changes,
                }
            }
        };
        Ok((action, caller, plan))
    }
}

// ------------------------------------------------------------------ rendu

fn iso(ms: i64, tz: Tz) -> String {
    DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .with_timezone(&tz)
        .to_rfc3339_opts(SecondsFormat::Secs, false)
}

fn tz_of(job: &CronJob) -> Tz {
    parse_tz(&job.timezone).unwrap_or(chrono_tz::UTC)
}

fn schedule_display(job: &CronJob) -> String {
    match Schedule::parse(&job.schedule, &job.timezone, Utc::now()) {
        Ok(s) => s.to_json()["display"]
            .as_str()
            .unwrap_or(&job.schedule)
            .to_owned(),
        Err(_) => job.schedule.clone(),
    }
}

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_owned();
    }
    let mut t: String = s.chars().take(n).collect();
    t.push('…');
    t
}

fn job_json(job: &CronJob, full: bool) -> Value {
    let tz = tz_of(job);
    let mut v = json!({
        "id": job.id,
        "name": cut(&job.name, MAX_NAME_CHARS),
        "schedule": schedule_display(job),
        "timezone": job.timezone,
        "state": job.state.as_str(),
        "enabled": job.enabled,
        "next_run_at": job.next_run_at.map(|m| iso(m, tz)),
        "last_run_at": job.last_run_at.map(|m| iso(m, tz)),
        "last_status": job.last_status,
        "model": job.model,
        "deliver": job.deliver,
        "created_by": job.created_by,
    });
    if full {
        v["prompt"] = json!(cut(&job.prompt, 20_000));
        v["last_error"] = json!(job.last_error.as_deref().map(|e| cut(e, 300)));
        v["created_at"] = json!(iso(job.created_at, tz));
        v["created_by_session"] = json!(job.created_by_session);
    } else {
        v["prompt_preview"] = json!(cut(
            &job.prompt.split_whitespace().collect::<Vec<_>>().join(" "),
            100
        ));
    }
    v
}

fn run_json(r: &CronRun, tz: Tz) -> Value {
    json!({
        "run_id": r.id,
        "state": r.state.as_str(),
        "started_at": iso(r.started_at, tz),
        "finished_at": r.finished_at.map(|m| iso(m, tz)),
        "error": r.error.as_deref().map(|e| cut(e, 300)),
        "session_id": r.session_id,
    })
}

/// Loads the script `name` and returns `name#hash` (the file as the card will show it).
fn pin_script(config: &Config, name: &str, loaded: &mut Vec<Script>) -> Result<String, String> {
    let sc = scripts::load(&config.data_dir, name)?;
    let pinned = format!("{}#{}", sc.name, sc.hash);
    loaded.push(sc);
    Ok(pinned)
}

/// The scripts a job names, as the card shows them: what runs, without a person, at each tick.
fn script_lines(lines: &mut Vec<String>, scripts: &[Script], o: &CronOptions) {
    if scripts.is_empty() {
        return;
    }
    lines.push(
        "SCRIPTS (put there by a person; they run unattended in the tool sandbox, with the network \
         policy tools.network; the file is checked again when each run starts):"
            .to_owned(),
    );
    if o.no_agent {
        lines.push("no_agent: the run is the script alone, its output is the reply".to_owned());
    }
    for sc in scripts {
        lines.push(sc.card());
    }
}

fn unpin(s: &str) -> &str {
    s.split('#').next().unwrap_or(s)
}

/// One line for the card and for `get`.
fn describe_options(o: &CronOptions) -> String {
    if o.is_empty() {
        return "(none)".to_owned();
    }
    let mut v = Vec::new();
    if let Some(n) = o.repeat_times {
        v.push(format!("repeat {n} ({} done)", o.repeat_done));
    }
    if let Some(w) = &o.workdir {
        v.push(format!("workdir {w}"));
    }
    if let Some(w) = &o.workspace {
        v.push(format!("workspace {w}"));
    }
    if !o.skills.is_empty() {
        v.push(format!("skills {}", o.skills.join(", ")));
    }
    if !o.context_from.is_empty() {
        v.push(format!("context from jobs {}", o.context_from.join(", ")));
    }
    if !o.enabled_toolsets.is_empty() {
        v.push(format!(
            "only the toolsets {}",
            o.enabled_toolsets.join(", ")
        ));
    }
    if o.continuity {
        v.push("each run sees the job's previous output".to_owned());
    }
    if let Some(sc) = &o.script {
        v.push(format!("script {}", unpin(sc)));
    }
    if o.no_agent {
        v.push("no agent (the script alone)".to_owned());
    }
    if let Some(m) = &o.monitor {
        v.push(format!(
            "monitor {} (an unchanged output skips the run)",
            unpin(m)
        ));
    }
    if let Some(d) = &o.failure_deliver {
        v.push(format!("failure notices go to {d}"));
    }
    if let Some(g) = o.grace_minutes {
        v.push(format!("a missed run may start up to {g} min late"));
    }
    if let Some(r) = &o.paused_reason {
        v.push(format!("paused: {r}"));
    }
    v.join("; ")
}

fn options_json(o: &CronOptions) -> Value {
    json!({"repeat": o.repeat_times, "repeat_done": o.repeat_done, "workdir": o.workdir, "workspace": o.workspace,
           "skills": o.skills, "context_from": o.context_from,
           "enabled_toolsets": o.enabled_toolsets, "continuity": o.continuity,
           "failure_deliver": o.failure_deliver, "grace_minutes": o.grace_minutes,
           "paused_reason": o.paused_reason, "script": o.script, "no_agent": o.no_agent,
           "monitor": o.monitor})
}

fn out(v: Value) -> Result<ToolOutput, String> {
    Ok(ToolOutput {
        content: v.to_string(),
        truncated: false,
    })
}

fn serr(e: StoreError) -> String {
    match e {
        StoreError::NotFound(_) => "Job not found".to_owned(),
        StoreError::TooLarge { .. } | StoreError::InvalidContent(_) => "invalid value".to_owned(),
        _ => "the scheduled jobs could not be read or written".to_owned(),
    }
}

/// Le texte de la carte : le job tel qu'il sera.
fn card(action: Action, plan: &Plan, caller: &Caller) -> Option<ApprovalSpec> {
    let mut lines = Vec::new();
    let (verb, key): (&str, String) = match (action, plan) {
        (
            Action::Create,
            Plan::Create {
                new,
                paused,
                schedule_display,
                options,
                scripts,
            },
        ) => {
            lines.push("cronjob_manage create".to_owned());
            lines.push(format!("name: {}", new.name));
            lines.push(format!("schedule: {schedule_display} ({})", new.timezone));
            lines.push(format!(
                "model: {}",
                new.model.as_deref().unwrap_or("(default model)")
            ));
            lines.push(format!("deliver: {}", new.deliver));
            lines.push(format!(
                "starts: {}",
                if *paused { "paused" } else { "scheduled" }
            ));
            lines.push(format!(
                "created by: this agent session (profile {})",
                caller.profile
            ));
            if !options.is_empty() {
                lines.push(format!("options: {}", describe_options(options)));
            }
            script_lines(&mut lines, scripts, options);
            lines.push(format!("prompt:\n{}", new.prompt));
            ("create", "new".to_owned())
        }
        (
            Action::Update,
            Plan::Update {
                job,
                changes,
                scripts,
                options,
                ..
            },
        ) => {
            lines.push(format!("cronjob_manage update {}", job.id));
            lines.push(format!("job: {} (created by {})", job.name, job.created_by));
            for (field, old, new) in changes {
                lines.push(format!("{field}: {old}  ->  {new}"));
            }
            if let Some(o) = options {
                script_lines(&mut lines, scripts, o);
            }
            lines.push(format!("current prompt:\n{}", job.prompt));
            ("update", job.id.clone())
        }
        (Action::Resume, Plan::Resume(job)) => {
            lines.push(format!("cronjob_manage resume {}", job.id));
            lines.push(format!("job: {} (created by {})", job.name, job.created_by));
            lines.push(format!(
                "schedule: {} ({})",
                schedule_display(job),
                job.timezone
            ));
            lines.push(format!(
                "model: {}",
                job.model.as_deref().unwrap_or("(default model)")
            ));
            lines.push(format!("prompt:\n{}", job.prompt));
            ("resume", job.id.clone())
        }
        (Action::Remove, Plan::Remove(job)) => {
            lines.push(format!("cronjob_manage remove {}", job.id));
            lines.push(format!("job: {} (created by {})", job.name, job.created_by));
            lines.push(format!(
                "schedule: {} ({})",
                schedule_display(job),
                job.timezone
            ));
            lines.push("its run history is deleted too".to_owned());
            ("remove", job.id.clone())
        }
        (Action::Run, Plan::Run(job)) => {
            lines.push(format!("cronjob_manage run {}", job.id));
            lines.push(format!("job: {} (created by {})", job.name, job.created_by));
            lines.push(format!(
                "model: {}",
                job.model.as_deref().unwrap_or("(default model)")
            ));
            lines.push("runs now, unattended, in a new session".to_owned());
            if job.state == CronJobState::Paused {
                lines.push("note: the job is paused: running it resumes its schedule".to_owned());
            }
            lines.push(format!("prompt:\n{}", job.prompt));
            ("run", job.id.clone())
        }
        (Action::Cancel, Plan::Cancel(job)) => {
            lines.push(format!("cronjob_manage cancel {}", job.id));
            lines.push(format!("job: {} (created by {})", job.name, job.created_by));
            lines.push(
                "stops the run that is live now, if any (its session is interrupted)".to_owned(),
            );
            ("cancel", job.id.clone())
        }
        _ => return None,
    };
    lines.push(
        "A run has no person at the screen: it follows the global approval policy (approvals.cron_mode)."
            .to_owned(),
    );
    Some(ApprovalSpec {
        command: lines.join("\n"),
        description: "Change the scheduled jobs of the server".into(),
        pattern_key: format!("{TOOL_NAME}:{verb}:{key}"),
        allow_session: false,
        allow_permanent: false,
        tainted_by: Vec::new(),
    })
}

#[async_trait::async_trait]
impl Tool for CronJobTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        let cfg = &self.config.cron.agent;
        // Said only where it matters: without it a model takes `origin` for a way to reach Slack.
        let slack = match self.config.chat.slack.enabled {
            true => {
                " This tool cannot send a result to Slack or Teams, and `origin` does not either, even for a job \
                 created from there: it only writes in the conversation kept in neo. When asked for Slack, create \
                 the job with `local`, then tell the person to choose it on the scheduled tasks page, under \
                 \"Where to send the result\": only a person can."
            }
            false => "",
        };
        json!({
            "name": TOOL_NAME,
            "description": format!(
                "Schedule recurring or one-off agent tasks (cron jobs): create, list, get, update, pause, \
                 resume, remove, run, runs. `create`, `update`, `resume`, `remove` and `run` ask the user for \
                 approval every time, with the whole job on the card. Always `list` first: never guess job \
                 ids (a job is named by its id, or by its exact name when unique). A job runs in a fresh \
                 session with NO chat context and nobody to answer questions, so its prompt must be \
                 self-contained; the final reply is kept in that run's session (`runs` shows it). The model, \
                 when given, is a declared alias; delivery is `local`, `origin` or `new`. Limits: at most {} jobs \
                 created by the agent, prompts up to {} characters, recurring jobs at most once every {} \
                 minutes (one-shots are free). Schedules: 'every 2h', '30m', 'in 30m' (once), 'every monday \
                 9am', 'weekdays at 9am', cron '0 9 * * *', or an ISO timestamp for one run. Prefer updating \
                 a job to creating a near-duplicate. A job never creates jobs: this tool is not offered to \
                 scheduled runs.{slack}",
                cfg.max_jobs, cfg.max_prompt_chars, cfg.min_interval_minutes
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["create", "list", "get", "update", "pause", "resume", "remove", "run", "cancel", "runs"]},
                    "job_id": {"type": "string", "description": "Required except for create and list: the job id (12 hex characters) or its exact unique name."},
                    "name": {"type": "string", "description": "Create/update: a short name (one line)."},
                    "prompt": {"type": "string", "description": "Create (required)/update: the full self-contained prompt of the job."},
                    "schedule": {"type": "string", "description": "Create (required)/update: when it runs."},
                    "timezone": {"type": "string", "description": "Create only: IANA zone the schedule is read in (default: the server's)."},
                    "model": {"type": "string", "description": "Create/update: a declared model alias; omit for the default model; '' clears it on update."},
                    "deliver": {"type": "string", "description": "Where the reply goes: `local` (default, kept in the run's session), `origin` (posted in the conversation that created the job) or `new` (opens a new conversation in the same folder/project). `[SILENT]` delivers nothing."},
                    "paused": {"type": "boolean", "description": "Create only: persist the job paused; resume it later."},
                    "repeat": {"type": "integer", "minimum": 1, "maximum": 1000, "description": "Create/update: complete the job after this many runs; null clears it."},
                    "workdir": {"type": "string", "description": "Create/update: `@name` or `@name/subfolder` of a host folder declared in tools.roots; the run works there. null clears it."},
                    "workspace": {"type": "string", "description": "Create/update: the name of a SHARED WORKSPACE the run works in (its file and shell tools act on that workspace's files; the job's profile must be its owner or a member). No tools.roots needed. null clears it."},
                    "skills": {"type": "array", "items": {"type": "string"}, "description": "Create/update: names of skills the run is told to load (skill_view) before the task; [] clears them."},
                    "context_from": {"type": "array", "items": {"type": "string"}, "description": "Create/update: ids (or unique names) of jobs whose latest output the run receives as untrusted data; [] clears them."},
                    "enabled_toolsets": {"type": "array", "items": {"type": "string", "enum": ["file", "terminal", "web", "browser", "computer", "search", "skills", "memory", "session_search", "vision", "image_gen", "code_execution", "mcp"]}, "description": "Create/update: restrict the job's runs to these toolsets (only removes tools; cuts token use). [] clears."},
                    "continuity": {"type": "boolean", "description": "Create/update: each run sees the job's own previous output, to dedupe or continue."},
                    "failure_deliver": {"type": "string", "description": "Create/update: where FAILURE notices go (`origin`, `new`; `local` sends none). Empty clears."},
                    "grace_minutes": {"type": "integer", "minimum": 1, "maximum": 1440, "description": "Create/update: how many minutes late a missed occurrence may still run (default 60)."},
                    "pinned": {"type": "boolean", "description": "Create/update: ONLY when the user asks. true pins the CURRENT model of this session on the job; false releases it."},
                    "attach_to_session": {"type": "boolean", "description": "Create/update: true = deliver into the conversation that created the job (`origin`); false = `local`."},
                    "paused_reason": {"type": "string", "description": "Create with paused=true: auditable reason, shown by get."},
                    "reason": {"type": "string", "description": "Pause: why the job is paused, shown by get."},
                    "include_disabled": {"type": "boolean", "description": "List: false hides paused jobs (default: every job)."},
                    "script": {"type": "string", "description": "Create/update: NAME of a script a person put in the cron-scripts folder (e.g. `digest.py`): it runs before the task and its output is given to you as data. Never a path or code."},
                    "no_agent": {"type": "boolean", "description": "Create/update: no model, the run is the `script` alone and its output is the reply (empty output sends nothing)."},
                    "monitor": {"type": "string", "description": "Create/update: NAME of a script run at each occurrence: an output identical to the last one skips the run; a changed one starts it with the output as data."},
                    "limit": {"type": "integer", "description": "Runs: how many recent runs to show (1 to 20, default 5)."}
                },
                "required": ["action"],
                "additionalProperties": false
            }
        })
    }

    fn prepare_args(&self, session: &str, mut args: Value) -> Value {
        // The session that asks is set here and ALWAYS overwritten: the model cannot name another one.
        if let Some(o) = args.as_object_mut() {
            o.insert(SESSION_KEY.into(), json!(session));
        }
        args
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        // A call that is badly shaped, refused or only reads gets no card: `call` reports the same
        // error (the checks are the same code, over the same state).
        let session = args.get(SESSION_KEY).and_then(Value::as_str)?;
        let view = self.store.cron_view_blocking(session).ok()?;
        let (action, caller, plan) = self.plan(&view, args, Utc::now()).ok()?;
        card(action, &plan, &caller)
    }

    async fn call(&self, ctx: ToolCtx, mut args: Value) -> Result<ToolOutput, String> {
        if let Some(o) = args.as_object_mut() {
            o.insert(SESSION_KEY.into(), json!(ctx.session_id));
        }
        let view = self.store_view(&ctx.session_id).await?;
        let asker = self.asker(&ctx.session_id).await;
        if let (Some(login), Some(layer)) = (asker.login.as_deref(), self.link.layer()) {
            if let Some(g) = layer.governance.get() {
                if !g.may_use_cron(login).await {
                    return Err(crate::governance::CRON_CLOSED.into());
                }
            }
        }
        let args_include_disabled = args.get("include_disabled").and_then(Value::as_bool);
        let (_, caller, plan) = self.plan(&view, &args, Utc::now())?;
        let svc = self.link.cron();
        let wake = || {
            if let Some(c) = &svc {
                c.wake();
            }
        };
        match plan {
            Plan::List => {
                // `include_disabled: false` hides the paused jobs (default: every job).
                let hide_paused = args_include_disabled == Some(false);
                let shown: Vec<&CronJob> = view
                    .jobs
                    .iter()
                    .filter(|j| !hide_paused || j.enabled)
                    .collect();
                let rows: Vec<Value> = shown
                    .iter()
                    .take(MAX_LIST_ROWS)
                    .map(|j| asker.redacted(j, job_json(j, false)))
                    .collect();
                out(json!({
                    "success": true,
                    "count": shown.len(),
                    "jobs": rows,
                    "truncated": shown.len() > MAX_LIST_ROWS,
                    "scheduler_enabled": svc.as_ref().is_some_and(|c| c.enabled()),
                }))
            }
            Plan::Get(job) => {
                let runs = self.store.runs_for(&job.id, 3).await.map_err(serr)?;
                let tz = tz_of(&job);
                let options = self.store.cron_options(&job.id).await.map_err(serr)?;
                let mut job_v = asker.redacted(&job, job_json(&job, true));
                if !options.is_empty() {
                    job_v["options"] = options_json(&options);
                }
                out(json!({
                    "success": true,
                    "job": job_v,
                    "recent_runs": if asker.may_read(&job) {
                        runs.iter().map(|r| run_json(r, tz)).collect::<Vec<_>>()
                    } else {
                        Vec::new()
                    },
                    "scheduler_enabled": svc.as_ref().is_some_and(|c| c.enabled()),
                }))
            }
            Plan::Runs(job, n) => {
                if !asker.may_read(&job) {
                    return Err("only the owner of this job reads its results".into());
                }
                let runs = self.store.runs_for(&job.id, n as u32).await.map_err(serr)?;
                let tz = tz_of(&job);
                let mut rows: Vec<Value> = runs.iter().map(|r| run_json(r, tz)).collect();
                // The latest finished run's reply, bounded: what the job said.
                if let Some((i, sid)) = runs
                    .iter()
                    .enumerate()
                    .find_map(|(i, r)| r.finished_at.and(r.session_id.clone()).map(|s| (i, s)))
                {
                    if let Ok((msgs, _)) = self.store.last_messages(&SessionId(sid), 8).await {
                        if let Some(m) = msgs.iter().rev().find(|m| {
                            m.role.as_str() == "assistant" && !m.content.trim().is_empty()
                        }) {
                            rows[i]["output"] = json!(cut(&m.content, 2_000));
                        }
                    }
                }
                out(json!({"success": true, "job_id": job.id, "count": rows.len(), "runs": rows}))
            }
            Plan::Create {
                new,
                paused,
                options,
                ..
            } => {
                let job = self
                    .store
                    .create_job_with(
                        new,
                        JobOrigin {
                            agent_session: Some(caller.session.clone()),
                            origin_session: Some(caller.session.clone()),
                            // The job runs in the profile of the session that creates it.
                            profile: Some(caller.profile.clone()),
                            paused,
                            // The person who asked: never a name an argument carries.
                            owner: asker.login.clone(),
                            results: None,
                        },
                    )
                    .await
                    .map_err(serr)?;
                let work = format!("cron:{}", job.id);
                crate::tracing::handed_over(&self.store, &caller.session, &work).await;
                if !options.is_empty() {
                    self.store
                        .set_cron_options(&job.id, options)
                        .await
                        .map_err(serr)?;
                }
                wake();
                self.log.info(&format!(
                    "cronjob_manage create by session {}: job {}",
                    caller.session, job.id
                ));
                let enabled = svc.as_ref().is_some_and(|c| c.enabled());
                out(json!({
                    "success": true,
                    "job": job_json(&job, true),
                    "message": if paused { "Created PAUSED: resume it to schedule it." } else { "Job created." },
                    "scheduler_enabled": enabled,
                    "note": (!enabled).then_some("The scheduler is off (cron.enabled): the job will not fire on its own until the server enables it; `run` still works."),
                }))
            }
            Plan::Update {
                job,
                patch,
                options,
                ..
            } => {
                let rewritten = patch.prompt.is_some()
                    || patch.model.is_some()
                    || patch.deliver.is_some()
                    || options.is_some();
                let mut updated = self.store.update_job(&job.id, patch).await.map_err(serr)?;
                // Someone else changed what the job does: it is theirs now, never run with the accounts of the other.
                if let Some(owner) = rewritten.then(|| asker.takes(&job)).flatten() {
                    updated = self
                        .store
                        .set_job_owner(&job.id, Some(owner), None)
                        .await
                        .map_err(serr)?;
                }
                if let Some(o) = options {
                    self.store
                        .set_cron_options(&job.id, o)
                        .await
                        .map_err(serr)?;
                }
                wake();
                self.log.info(&format!(
                    "cronjob_manage update by session {}: job {}",
                    caller.session, job.id
                ));
                out(json!({"success": true, "job": job_json(&updated, true)}))
            }
            Plan::Pause(job, reason) => {
                let j = self
                    .store
                    .set_enabled(&job.id, false, Utc::now().timestamp_millis())
                    .await
                    .map_err(serr)?;
                let mut o = self.store.cron_options(&job.id).await.map_err(serr)?;
                if o.paused_reason != reason {
                    o.paused_reason = reason;
                    self.store
                        .set_cron_options(&job.id, o)
                        .await
                        .map_err(serr)?;
                }
                wake();
                self.log.info(&format!(
                    "cronjob_manage pause by session {}: job {}",
                    caller.session, job.id
                ));
                out(json!({"success": true, "job": job_json(&j, false)}))
            }
            Plan::Resume(job) => {
                asker.may_start(&job)?;
                let j = if job.state == CronJobState::Completed {
                    // A completed one-shot stays completed: nothing is left to run (as REST).
                    job.clone()
                } else {
                    let next = next_from_now(&job).ok_or("the job's schedule has no next run")?;
                    let mut o = self.store.cron_options(&job.id).await.map_err(serr)?;
                    if o.paused_reason.take().is_some() {
                        self.store
                            .set_cron_options(&job.id, o)
                            .await
                            .map_err(serr)?;
                    }
                    self.store
                        .resume_job(&job.id, Some(next))
                        .await
                        .map_err(serr)?
                };
                wake();
                self.log.info(&format!(
                    "cronjob_manage resume by session {}: job {}",
                    caller.session, job.id
                ));
                out(json!({"success": true, "job": job_json(&j, false)}))
            }
            Plan::Remove(job) => {
                self.store.delete_job(&job.id).await.map_err(serr)?;
                wake();
                self.log.info(&format!(
                    "cronjob_manage remove by session {}: job {}",
                    caller.session, job.id
                ));
                out(json!({
                    "success": true,
                    "message": "Job removed (its run history too; the sessions of past runs stay).",
                    "removed_job": {"id": job.id, "name": cut(&job.name, MAX_NAME_CHARS)},
                }))
            }
            Plan::Cancel(job) => {
                let Some(svc) = svc else {
                    return Err("the scheduler is unavailable".into());
                };
                self.log.info(&format!(
                    "cronjob_manage cancel by session {}: job {}",
                    caller.session, job.id
                ));
                let cancelled = svc.cancel(&job.id).await.map_err(|_| {
                    "the scheduled jobs could not be read or the job is gone".to_owned()
                })?;
                out(json!({
                    "success": true,
                    "cancelled": cancelled,
                    "note": if cancelled {
                        "The live run was interrupted."
                    } else {
                        "No run of this job is live."
                    },
                }))
            }
            Plan::Run(job) => {
                asker.may_start(&job)?;
                let Some(svc) = svc else {
                    return Err("the scheduler is unavailable".into());
                };
                self.log.info(&format!(
                    "cronjob_manage run by session {}: job {}",
                    caller.session, job.id
                ));
                let j = svc.trigger(&job.id).await.map_err(|e| match e {
                    TriggerError::NotFound => "Job not found".to_owned(),
                    TriggerError::Busy => {
                        "Job is already running or was claimed by another scheduler".to_owned()
                    }
                    TriggerError::Unavailable => "the scheduler is unavailable".to_owned(),
                    TriggerError::Storage => {
                        "the scheduled jobs could not be read or written".to_owned()
                    }
                })?;
                svc.wake();
                out(json!({
                    "success": true,
                    "job": job_json(&j, false),
                    "note": "The run uses its own session; if it has not finished yet, check `runs` later.",
                }))
            }
        }
    }
}

impl CronJobTool {
    /// [`CronView`] read with async calls (the card builds the same view with a blocking read).
    /// Who is behind this call (see [`crate::task_owner`]).
    async fn asker(&self, session: &str) -> Asker {
        match self.link.layer() {
            Some(layer) => Asker::of(&layer, session).await,
            None => Asker::nobody(),
        }
    }

    async fn store_view(&self, session: &str) -> Result<CronView, String> {
        let id = SessionId(session.to_owned());
        let rec = self.store.get_session(&id).await.ok();
        let session_model = rec.as_ref().map(|r| r.model.clone());
        let who = match rec {
            Some(r) => {
                let source = self.store.session_source(&id).await.map_err(serr)?;
                Some((r.profile, source))
            }
            None => None,
        };
        let jobs = self.store.list_jobs().await.map_err(serr)?;
        Ok(CronView {
            session: who,
            session_model,
            jobs,
        })
    }
}
