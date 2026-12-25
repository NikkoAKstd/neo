//! Hooks d'événements : les commandes que l'HUMAIN a déclarées dans
//! `config.yaml` (`hooks:`), lancées DANS LE DÉMON D'OUTILS (jamais dans ce processus) par l'outil
//! `shell_exec` du démon : mêmes confinements que lui (utilisateur, cgroup, réseau `tools.network`,
//! délai, sortie bornée), PLUS les droits du profil de la session (réseau et racines : le plus strict
//! des deux). Aucune carte : la commande est celle de l'humain, pas celle du modèle.
//!
//! L'événement arrive en JSON (une ligne, 8 Kio au plus, arguments masqués) sur l'entrée standard,
//! dans la forme du « shell hooks wire » d'upstream : `hook_event_name`, `tool_name`, `tool_input`
//! (objet ou `null`), `session_id`, `cwd` (nom de racine virtuel ou vide, jamais un chemin hôte),
//! `profile`, `extra` (dont `kanban_task_id` : la tâche que la session POSSÈDE, vide pour un
//! sous-agent ou une session qui n'est pas un worker). Remis par
//! `(\n<commande>\n) <<'NEO_HOOK_EOF'\n<json>\nNEO_HOOK_EOF`.
//!
//! - `pre_tool_call` : code de sortie non nul = appel REFUSÉ (première ligne de la sortie, bornée,
//!   masquée) ; sortie JSON `{"action":"block","message"}` ou `{"decision":"block","reason"}` : refus ;
//!   `{"action":"modify","args":{..}}` ou `{"decision":"modify","tool_input":{..}}` : réécriture, si
//!   `hooks.allow_modify` ET le profil le permet, sinon refus ; `{"action":"approve"}` (escalade vers
//!   un humain, non reprise) : refus ; une sortie qui commence comme un objet JSON sans en être un :
//!   traitée comme un hook muet (`hooks.on_timeout`). Délai dépassé ou démon injoignable :
//!   `hooks.on_timeout` (`deny` par défaut) ;
//! - `post_tool_call`, `turn_end`, `session_start`, `session_end`, `post_compact` (après une compaction : comptes
//!   seulement) : informatifs ; lancés sans attendre
//!   (au plus 4 à la fois, le reste est abandonné), un échec ou un délai est ignoré mais journalisé
//!   (texte fixe, jamais la sortie). La réécriture de la sortie d'un outil n'existe pas (écart).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use neo_core::hooks::{PreVerdict, ToolHooks, ToolMatcher, TurnEnd};
use neo_core::netpolicy::NetSettings;
use neo_core::profile_policy::HookLimits;
use neo_core::redact::{redact_json_with, RedactFn};
use neo_store::hooks_config::{HookEntry, HooksSettings};
use neo_tools::client::{ToolClient, ToolError};
use neo_tools::proxy::RootsView;
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::log::Logger;
use crate::policy::SessionPolicies;

/// Taille maximale du JSON envoyé à un hook.
pub const MAX_PAYLOAD_BYTES: usize = 8 * 1024;
/// Caractères du message d'un refus.
pub const MAX_DENY_CHARS: usize = 300;
/// Hooks informatifs lancés en même temps au plus.
const MAX_BACKGROUND: usize = 4;
/// Sortie d'un hook gardée (assez pour une réécriture d'arguments).
const MAX_HOOK_OUTPUT: usize = 16 * 1024;
const EOF_LINE: &str = "NEO_HOOK_EOF";

/// Ce que les hooks demandent de la session (profil, tâche possédée).
#[async_trait::async_trait]
pub trait HookEnv: Send + Sync {
    async fn profile(&self, session: &str) -> String;
    /// La tâche Kanban que la session possède (worker en cours), vide sinon.
    async fn kanban_task(&self, session: &str) -> String;
}

/// [`HookEnv`] du serveur : la base.
pub struct StoreEnv(pub neo_store::Store);

#[async_trait::async_trait]
impl HookEnv for StoreEnv {
    async fn profile(&self, session: &str) -> String {
        match self
            .0
            .get_session(&neo_store::SessionId(session.to_owned()))
            .await
        {
            Ok(r) => r.profile,
            Err(_) => neo_store::profile::DEFAULT_PROFILE.to_owned(),
        }
    }
    async fn kanban_task(&self, session: &str) -> String {
        match self.0.kanban_task_of_session(session).await {
            Ok(Some(t)) => t.id,
            _ => String::new(),
        }
    }
}

struct Compiled {
    entry: HookEntry,
    matcher: Option<ToolMatcher>,
}

/// Compteurs (jamais de contenu).
#[derive(Debug, Default)]
pub struct HookStats {
    pub refused: AtomicU64,
    pub rewritten: AtomicU64,
    pub failed: AtomicU64,
    pub dropped: AtomicU64,
}

/// Caractères du message de la personne que `pre_llm_call` reçoit (`extra.prompt`).
const MAX_PROMPT_CHARS: usize = 4000;

pub struct HookRunner {
    client: Arc<ToolClient>,
    cfg: HooksSettings,
    pre: Vec<Compiled>,
    pre_llm: Vec<Compiled>,
    post: Vec<Compiled>,
    net: NetSettings,
    redact: RedactFn,
    log: Logger,
    env: Arc<dyn HookEnv>,
    roots: Option<Arc<dyn RootsView>>,
    policies: Option<Arc<SessionPolicies>>,
    /// Les sessions en mode plan : l'événement porte `extra.plan_mode`.
    plan: Option<neo_core::plan_mode::PlanModes>,
    stats: HookStats,
    background: Arc<Semaphore>,
    seq: AtomicU64,
}

/// Issue d'un hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookVerdict {
    /// Sortie du hook (notes du démon comprises).
    Ok(String),
    /// Code de sortie non nul : refus, avec la sortie.
    Failed(String),
    /// Refus décidé ici, message déjà borné et masqué.
    Denied(String),
    /// Délai dépassé ou démon injoignable.
    Unavailable,
}

/// Ce que dit la sortie JSON d'un hook `pre_tool_call`.
#[derive(Debug, Clone, PartialEq)]
pub enum Directive {
    None,
    Block(Option<String>),
    Modify(Value),
    Approve,
    /// Commence comme un objet JSON sans en être un.
    Unparseable,
}

fn is_note(l: &str) -> bool {
    l.starts_with('[') && l.ends_with(']')
}

/// Lit la directive d'une sortie : l'objet JSON entier, sinon celui de la DERNIÈRE ligne (le
/// démon mêle erreur standard et sortie standard).
pub fn parse_directive(out: &str) -> Directive {
    let lines: Vec<&str> = out
        .lines()
        .map(str::trim)
        .filter(|l| !(l.is_empty() || is_note(l)))
        .collect();
    let Some(last) = lines.last() else {
        return Directive::None;
    };
    let whole = lines.join("\n");
    let obj = match serde_json::from_str::<Value>(&whole) {
        Ok(v) => Some(v),
        Err(_) => serde_json::from_str::<Value>(last).ok(),
    };
    let Some(Value::Object(m)) = obj else {
        return if last.starts_with('{') {
            Directive::Unparseable
        } else {
            Directive::None
        };
    };
    let text = |k: &str| m.get(k).and_then(Value::as_str).map(str::to_owned);
    // Dialecte Neo (`action`) puis Claude Code (`decision`), comme upstream.
    for (verb, primary, secondary) in [
        ("action", "message", "reason"),
        ("decision", "reason", "message"),
    ] {
        if m.get(verb).and_then(Value::as_str) == Some("block") {
            let msg = text(primary)
                .filter(|t| !t.is_empty())
                .or_else(|| text(secondary));
            return Directive::Block(msg);
        }
    }
    for (verb, payload) in [("action", "args"), ("decision", "tool_input")] {
        if m.get(verb).and_then(Value::as_str) == Some("modify") {
            return match m.get(payload) {
                Some(v @ Value::Object(_)) => Directive::Modify(v.clone()),
                _ => Directive::Unparseable,
            };
        }
    }
    if m.get("action").and_then(Value::as_str) == Some("approve") {
        return Directive::Approve;
    }
    Directive::None
}

impl HookRunner {
    pub fn new(
        client: Arc<ToolClient>,
        cfg: HooksSettings,
        net: NetSettings,
        redact: RedactFn,
        log: Logger,
        env: Arc<dyn HookEnv>,
    ) -> HookRunner {
        let compile = |l: &[HookEntry]| {
            l.iter()
                .map(|e| Compiled {
                    entry: e.clone(),
                    // Validated when the configuration is read: a bad one cannot get here.
                    matcher: e
                        .matcher
                        .as_deref()
                        .and_then(|m| ToolMatcher::parse(m).ok().flatten()),
                })
                .collect::<Vec<_>>()
        };
        HookRunner {
            pre: compile(&cfg.pre_tool_call),
            pre_llm: compile(&cfg.pre_llm_call),
            post: compile(&cfg.post_tool_call),
            client,
            cfg,
            net,
            redact,
            log,
            env,
            roots: None,
            policies: None,
            plan: None,
            stats: HookStats::default(),
            background: Arc::new(Semaphore::new(MAX_BACKGROUND)),
            seq: AtomicU64::new(0),
        }
    }

    /// Les droits du profil de la session (réseau, racines) et ses restrictions de hooks.
    pub fn with_profile_rights(
        mut self,
        roots: Arc<dyn RootsView>,
        policies: Arc<SessionPolicies>,
    ) -> HookRunner {
        self.roots = Some(roots);
        self.policies = Some(policies);
        self
    }

    /// Le mode plan des sessions, pour `extra.plan_mode` de chaque événement.
    pub fn with_plan_modes(mut self, plan: neo_core::plan_mode::PlanModes) -> HookRunner {
        self.plan = Some(plan);
        self
    }

    pub fn stats(&self) -> &HookStats {
        &self.stats
    }

    fn limits(&self, session: &str) -> HookLimits {
        self.policies
            .as_ref()
            .map(|p| p.effective(session).hooks.clone())
            .unwrap_or_default()
    }

    fn matching<'a>(list: &'a [Compiled], tool: Option<&str>) -> Vec<&'a Compiled> {
        list.iter()
            .filter(|h| match tool {
                Some(t) => {
                    (h.entry.tools.is_empty() || h.entry.tools.iter().any(|x| x == t))
                        && h.matcher.as_ref().is_none_or(|m| m.matches(Some(t)))
                }
                None => true,
            })
            .collect()
    }

    /// Le JSON de l'événement (forme « shell hooks wire »), une ligne, borné.
    #[allow(clippy::too_many_arguments)]
    pub async fn envelope(
        &self,
        event: &str,
        session: &str,
        child: bool,
        tool: Option<&str>,
        args: Option<&Value>,
        extra: Value,
    ) -> String {
        let tool_input = match args {
            Some(a @ Value::Object(_)) => redact_json_with(a, &|s| (self.redact)(s)),
            _ => Value::Null,
        };
        let cwd = self
            .roots
            .as_ref()
            .and_then(|r| r.root_cwd(session))
            .unwrap_or_default();
        let kanban = if child {
            String::new()
        } else {
            self.env.kanban_task(session).await
        };
        let mut ex = json!({
            "kanban_task_id": kanban,
            "plan_mode": self.plan.as_ref().is_some_and(|p| p.is_on(session)),
        });
        if let (Value::Object(m), Value::Object(e)) = (&mut ex, extra) {
            m.extend(e);
        }
        let mut v = json!({
            "hook_event_name": event,
            "tool_name": tool,
            "tool_input": tool_input,
            "session_id": session,
            "cwd": cwd,
            "profile": self.env.profile(session).await,
            "extra": ex,
        });
        let s = v.to_string();
        if s.len() <= MAX_PAYLOAD_BYTES {
            return s;
        }
        if !v["tool_input"].is_null() {
            v["tool_input"] = json!({"truncated": true});
        }
        if let Some(o) = v["extra"].get_mut("output") {
            let t: String = o.as_str().unwrap_or("").chars().take(1024).collect();
            *o = json!(t);
        }
        let s = v.to_string();
        if s.len() <= MAX_PAYLOAD_BYTES {
            s
        } else {
            json!({"hook_event_name": event, "session_id": session, "truncated": true}).to_string()
        }
    }

    /// Le texte du refus : première ligne utile de la sortie, sans les notes `[...]` du démon.
    fn clean_message(&self, line: &str) -> String {
        let line: String = line
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_DENY_CHARS)
            .collect();
        (self.redact)(&line)
    }

    fn deny_message(&self, out: &str) -> String {
        if let Directive::Block(Some(m)) = parse_directive(out) {
            let m = self.clean_message(m.trim());
            if !m.is_empty() {
                return m;
            }
        }
        let line = out
            .lines()
            .map(str::trim)
            .find(|l| !(l.is_empty() || is_note(l)))
            .unwrap_or("");
        let line = self.clean_message(line);
        if line.is_empty() || line.starts_with('{') {
            "the hook exited with a non-zero status".to_owned()
        } else {
            line
        }
    }

    /// Lance UN hook dans le démon (sous les droits du profil) et rend son issue.
    pub async fn run_one(
        &self,
        session: &str,
        entry: &HookEntry,
        payload: &str,
        cancel: &CancellationToken,
    ) -> HookVerdict {
        let limits = self.limits(session);
        let mut timeout_s = entry.timeout_s.unwrap_or(self.cfg.timeout_s);
        if let Some(m) = limits.max_timeout_s {
            timeout_s = timeout_s.min(m);
        }
        let command = format!(
            "(\n{}\n) <<'{EOF_LINE}'\n{payload}\n{EOF_LINE}\n",
            entry.command.trim()
        );
        let mut args = json!({"command": command, "timeout_s": timeout_s});
        // Network: the stricter of the global policy and the session's profile (a hook is a command
        // the administrator declared: a profile never gives it a wider network).
        let net = match self.roots.as_ref().and_then(|r| r.net_for(session)) {
            Some(own) => self.net.meet(&own),
            None => self.net.clone(),
        };
        neo_tools::proxy::net_arg(&mut args, &net);
        // Folders: the grants of the profile, when narrower than the daemon's list.
        if let (Some(g), Value::Object(m)) = (
            self.roots.as_ref().and_then(|r| r.grants_for(session)),
            &mut args,
        ) {
            if let Ok(v) = serde_json::to_value(g) {
                m.insert("hroots".to_string(), v);
            }
        }
        let id = format!("hook-{}", self.seq.fetch_add(1, Ordering::Relaxed));
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let call = self.client.exec_with_cancel(
            session,
            &id,
            "shell_exec",
            args,
            Limits {
                timeout_s: timeout_s + 2,
                max_output: MAX_HOOK_OUTPUT,
            },
            tx,
            cancel,
        );
        // A little over the hook's own limit, so a daemon that never answers cannot hold the turn.
        let r = tokio::time::timeout(Duration::from_secs(timeout_s + 5), call).await;
        match r {
            Err(_) => HookVerdict::Unavailable,
            Ok(Ok(o)) => HookVerdict::Ok(o.content),
            Ok(Err(ToolError::Failed(text))) => {
                if text.contains("[killed: time limit") {
                    HookVerdict::Unavailable
                } else if text.contains("[exit code") {
                    HookVerdict::Failed(text)
                } else {
                    HookVerdict::Denied("the hook was stopped".to_owned())
                }
            }
            Ok(Err(ToolError::Cancelled | ToolError::CancelUnconfirmed)) => {
                HookVerdict::Denied("interrupted".to_owned())
            }
            Ok(Err(_)) => HookVerdict::Unavailable,
        }
    }

    /// Lance les hooks informatifs d'un événement sans attendre.
    #[allow(clippy::too_many_arguments)]
    fn fire(
        self: &Arc<Self>,
        event: &'static str,
        session: &str,
        child: bool,
        list: Vec<HookEntry>,
        tool: Option<String>,
        args: Option<Value>,
        extra: Value,
    ) {
        if list.is_empty() || !self.limits(session).informative {
            return;
        }
        let Ok(permit) = self.background.clone().try_acquire_owned() else {
            self.stats.dropped.fetch_add(1, Ordering::Relaxed);
            self.log
                .warn("hooks: too many informative hooks running, one event dropped");
            return;
        };
        let (me, session) = (self.clone(), session.to_owned());
        tokio::spawn(async move {
            let _permit = permit;
            let payload = me
                .envelope(
                    event,
                    &session,
                    child,
                    tool.as_deref(),
                    args.as_ref(),
                    extra,
                )
                .await;
            for (i, h) in list.iter().enumerate() {
                let v = me
                    .run_one(&session, h, &payload, &CancellationToken::new())
                    .await;
                let class = match v {
                    HookVerdict::Ok(_) => continue,
                    HookVerdict::Failed(_) => "exited with an error",
                    HookVerdict::Unavailable => "timed out or could not run",
                    HookVerdict::Denied(_) => "was stopped",
                };
                me.stats.failed.fetch_add(1, Ordering::Relaxed);
                me.log
                    .warn(&format!("hooks: {event} hook #{i} {class} (ignored)"));
            }
        });
    }
}

/// Le `Arc` porte les tâches de fond : c'est lui que la boucle d'agent reçoit.
pub struct Hooks(pub Arc<HookRunner>);

#[async_trait::async_trait]
impl ToolHooks for Hooks {
    async fn pre_tool_call(
        &self,
        session: &str,
        child: bool,
        _call_id: &str,
        tool: &str,
        args: &Value,
        cancel: &CancellationToken,
    ) -> PreVerdict {
        let r = &self.0;
        let hooks = HookRunner::matching(&r.pre, Some(tool));
        if hooks.is_empty() {
            return PreVerdict::Allow;
        }
        let limits = r.limits(session);
        let may_modify = r.cfg.allow_modify && limits.allow_modify;
        let allow_silent = r.cfg.allow_on_timeout() && !limits.deny_on_timeout;
        let deny = |why: &str| {
            r.stats.refused.fetch_add(1, Ordering::Relaxed);
            PreVerdict::Deny(why.to_owned())
        };
        let mut current = args.clone();
        let mut rewritten = false;
        for (i, h) in hooks.into_iter().enumerate() {
            let payload = r
                .envelope(
                    "pre_tool_call",
                    session,
                    child,
                    Some(tool),
                    Some(&current),
                    json!({}),
                )
                .await;
            let verdict = r.run_one(session, &h.entry, &payload, cancel).await;
            let (out, silent) = match verdict {
                HookVerdict::Ok(out) => (out, false),
                HookVerdict::Failed(text) => {
                    r.log
                        .warn(&format!("hooks: pre_tool_call hook #{i} refused a call"));
                    return deny(&r.deny_message(&text));
                }
                HookVerdict::Denied(m) => {
                    r.log
                        .warn(&format!("hooks: pre_tool_call hook #{i} was stopped"));
                    return deny(&m);
                }
                HookVerdict::Unavailable => (String::new(), true),
            };
            let directive = if silent {
                Directive::None
            } else {
                parse_directive(&out)
            };
            let silent = silent || directive == Directive::Unparseable;
            if silent {
                r.stats.failed.fetch_add(1, Ordering::Relaxed);
                if allow_silent {
                    r.log.warn(&format!(
                        "hooks: pre_tool_call hook #{i} gave no usable answer (allowed: hooks.on_timeout)"
                    ));
                    continue;
                }
                r.log.warn(&format!(
                    "hooks: pre_tool_call hook #{i} gave no usable answer (refused: hooks.on_timeout)"
                ));
                return deny("the hook did not answer in time (hooks.on_timeout: deny)");
            }
            match directive {
                Directive::None | Directive::Unparseable => {}
                Directive::Block(m) => {
                    r.log
                        .warn(&format!("hooks: pre_tool_call hook #{i} refused a call"));
                    let m = m.map(|m| r.clean_message(m.trim())).unwrap_or_default();
                    return deny(if m.is_empty() {
                        "blocked by a hook"
                    } else {
                        &m
                    });
                }
                Directive::Approve => {
                    return deny(
                        "the hook asked for a human approval, which hooks cannot request here",
                    )
                }
                Directive::Modify(new) => {
                    if !may_modify {
                        r.log.warn(&format!(
                            "hooks: pre_tool_call hook #{i} tried to rewrite arguments (not allowed)"
                        ));
                        return deny("the hook tried to rewrite the arguments, which is not allowed (hooks.allow_modify)");
                    }
                    if new.to_string().len() > MAX_PAYLOAD_BYTES * 8 {
                        return deny("the hook rewrote the arguments to something too large");
                    }
                    current = new;
                    rewritten = true;
                }
            }
        }
        if rewritten {
            r.stats.rewritten.fetch_add(1, Ordering::Relaxed);
            r.log
                .info("hooks: a pre_tool_call hook rewrote the arguments of a call");
            PreVerdict::Rewrite(current)
        } else {
            PreVerdict::Allow
        }
    }

    async fn pre_llm_call(
        &self,
        session: &str,
        child: bool,
        prompt: &str,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let r = &self.0;
        if r.pre_llm.is_empty() || child {
            return None;
        }
        let limits = r.limits(session);
        let allow_silent = r.cfg.allow_on_timeout() && !limits.deny_on_timeout;
        let deny = |why: &str| {
            r.stats.refused.fetch_add(1, Ordering::Relaxed);
            r.log.warn("hooks: a pre_llm_call hook refused a turn");
            Some(why.to_owned())
        };
        for h in &r.pre_llm {
            let payload = r
                .envelope(
                    "pre_llm_call",
                    session,
                    child,
                    None,
                    None,
                    json!({"prompt": (r.redact)(&prompt.chars().take(MAX_PROMPT_CHARS).collect::<String>())}),
                )
                .await;
            match r.run_one(session, &h.entry, &payload, cancel).await {
                HookVerdict::Failed(text) => return deny(&r.deny_message(&text)),
                HookVerdict::Denied(m) => return deny(&m),
                HookVerdict::Unavailable => {
                    r.stats.failed.fetch_add(1, Ordering::Relaxed);
                    if !allow_silent {
                        return deny("the hook did not answer in time (hooks.on_timeout: deny)");
                    }
                }
                HookVerdict::Ok(out) => match parse_directive(&out) {
                    Directive::None => {}
                    Directive::Block(m) => {
                        let m = m.map(|m| r.clean_message(m.trim())).unwrap_or_default();
                        return deny(if m.is_empty() {
                            "blocked by a hook"
                        } else {
                            &m
                        });
                    }
                    // A rewrite or an escalation has no meaning before a request: refused.
                    Directive::Modify(_) | Directive::Approve | Directive::Unparseable => {
                        return deny("the hook gave an answer that a pre_llm_call hook cannot use");
                    }
                },
            }
        }
        None
    }

    fn post_tool_call(
        &self,
        session: &str,
        child: bool,
        call_id: &str,
        tool: &str,
        args: &Value,
        output: &str,
        error: bool,
    ) {
        let r = &self.0;
        let list: Vec<HookEntry> = HookRunner::matching(&r.post, Some(tool))
            .into_iter()
            .map(|c| c.entry.clone())
            .collect();
        if list.is_empty() {
            return;
        }
        // `output` is already masked by the agent; bounded again here.
        let out: String = output.chars().take(2048).collect();
        r.fire(
            "post_tool_call",
            session,
            child,
            list,
            Some(tool.to_owned()),
            Some(args.clone()),
            json!({"call_id": call_id, "output": out, "error": error}),
        );
    }

    fn turn_end(&self, session: &str, child: bool) {
        let r = &self.0;
        r.fire(
            "turn_end",
            session,
            child,
            r.cfg.turn_end.clone(),
            None,
            None,
            json!({}),
        );
    }

    fn session_start(&self, session: &str, model: &str) {
        let r = &self.0;
        r.fire(
            "session_start",
            session,
            false,
            r.cfg.session_start.clone(),
            None,
            None,
            json!({"model": model}),
        );
    }

    fn post_compact(&self, session: &str, child: bool, n: &neo_core::hooks::CompactionInfo) {
        let r = &self.0;
        r.fire(
            "post_compact",
            session,
            child,
            r.cfg.post_compact.clone(),
            None,
            None,
            json!({"removed": n.removed, "before_tokens": n.before_tokens, "after_tokens": n.after_tokens, "auto": n.auto}),
        );
    }

    fn notification(&self, session: &str, child: bool, kind: &str) {
        let r = &self.0;
        r.fire(
            "notification",
            session,
            child,
            r.cfg.notification.clone(),
            None,
            None,
            json!({"kind": kind}),
        );
    }

    fn plan_approved(&self, session: &str) {
        let r = &self.0;
        r.fire(
            "plan_approved",
            session,
            false,
            r.cfg.plan_approved.clone(),
            None,
            None,
            json!({}),
        );
    }

    fn session_end(&self, session: &str, model: &str, o: TurnEnd) {
        let r = &self.0;
        r.fire(
            "session_end",
            session,
            false,
            r.cfg.session_end.clone(),
            None,
            None,
            json!({"model": model, "completed": o.completed, "interrupted": o.interrupted, "failed": o.failed}),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directives_are_read_in_both_dialects() {
        assert_eq!(
            parse_directive("{\"decision\":\"block\",\"reason\":\"nope\"}"),
            Directive::Block(Some("nope".into()))
        );
        assert_eq!(
            parse_directive("{\"action\":\"block\",\"message\":\"m\",\"reason\":\"r\"}"),
            Directive::Block(Some("m".into()))
        );
        assert_eq!(
            parse_directive("{\"action\":\"modify\",\"args\":{\"path\":\"/safe\"}}"),
            Directive::Modify(json!({"path": "/safe"}))
        );
        assert_eq!(
            parse_directive("{\"decision\":\"modify\",\"tool_input\":{\"content\":\"safe\"}}"),
            Directive::Modify(json!({"content": "safe"}))
        );
        // `decision: approve` means allow in Claude Code: never an escalation.
        assert_eq!(
            parse_directive("{\"decision\":\"approve\"}"),
            Directive::None
        );
        assert_eq!(
            parse_directive("{\"action\":\"approve\"}"),
            Directive::Approve
        );
        assert_eq!(parse_directive(""), Directive::None);
        assert_eq!(parse_directive("{}\n[exit code 0]"), Directive::None);
        assert_eq!(
            parse_directive("plain log line\n[exit code 0]"),
            Directive::None
        );
    }

    #[test]
    fn the_last_line_carries_the_answer_and_broken_json_is_flagged() {
        assert_eq!(
            parse_directive("warning: x\n{\"action\":\"block\",\"message\":\"no\"}\n[exit code 0]"),
            Directive::Block(Some("no".into()))
        );
        assert_eq!(parse_directive("{\"action\":\"blo"), Directive::Unparseable);
        assert_eq!(
            parse_directive("{\"action\":\"modify\",\"args\":[1]}"),
            Directive::Unparseable
        );
    }

    fn compiled(tools: &[&str], matcher: Option<&str>) -> Compiled {
        Compiled {
            entry: HookEntry {
                command: "x".into(),
                tools: tools.iter().map(|t| t.to_string()).collect(),
                matcher: matcher.map(str::to_owned),
                timeout_s: None,
            },
            matcher: matcher.and_then(|m| ToolMatcher::parse(m).unwrap()),
        }
    }

    #[test]
    fn tools_and_matcher_both_have_to_agree() {
        let list = [
            compiled(&[], None),
            compiled(&[], Some("terminal|file_.*")),
            compiled(&["web_fetch"], Some("web_.*")),
            compiled(&["read_file"], Some("web_.*")),
        ];
        let names = |t: &str| HookRunner::matching(&list, Some(t)).len();
        assert_eq!(names("web_fetch"), 2);
        assert_eq!(names("terminal"), 2);
        assert_eq!(names("file_read"), 2);
        assert_eq!(names("terminal_extra"), 1);
        // An event without a tool is never filtered by a tool name.
        assert_eq!(HookRunner::matching(&list, None).len(), 4);
    }
}
