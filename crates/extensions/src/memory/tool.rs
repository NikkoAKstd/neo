//! Outil `memory` (schéma d'upstream `tools/memory_tool.py`, actions add|patch|remove).

use std::sync::Arc;

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::{json, Value};

use super::store::{MemoryOp, MemoryRefusal, MemoryStore, MemoryTarget, MAX_OPERATIONS};

const NOTE: &str = "Write saved. This update is complete — do not repeat it.";
const APPROVAL_COMMAND_MAX: usize = 2048;

/// Informé d'une écriture réussie de l'outil `memory` (`on_memory_write` des fournisseurs).
pub trait MemoryWriteObserver: Send + Sync {
    /// `action` : add|patch|remove ; `target` : memory|user ; `content` : texte écrit (pour
    /// `remove`, le texte retiré).
    fn written(&self, session_id: &str, action: &str, target: &str, content: &str);
}

/// Which store a session writes to: one for the whole server, or one per profile.
#[async_trait::async_trait]
pub trait MemoryResolver: Send + Sync {
    async fn store_for(&self, session_id: &str) -> Option<Arc<MemoryStore>>;
}

struct Fixed(Arc<MemoryStore>);

#[async_trait::async_trait]
impl MemoryResolver for Fixed {
    async fn store_for(&self, _session_id: &str) -> Option<Arc<MemoryStore>> {
        Some(self.0.clone())
    }
}

pub struct MemoryTool {
    store: Arc<MemoryStore>,
    resolver: Arc<dyn MemoryResolver>,
    write_approval: bool,
    observer: Option<Arc<dyn MemoryWriteObserver>>,
}

impl MemoryTool {
    pub fn new(store: Arc<MemoryStore>, write_approval: bool) -> Self {
        MemoryTool {
            resolver: Arc::new(Fixed(store.clone())),
            store,
            write_approval,
            observer: None,
        }
    }

    /// Writes go to the store the resolver gives for the session (`store`, whose limits make the
    /// schema, stays the fallback).
    pub fn with_resolver(mut self, r: Arc<dyn MemoryResolver>) -> Self {
        self.resolver = r;
        self
    }

    pub fn with_observer(mut self, o: Arc<dyn MemoryWriteObserver>) -> Self {
        self.observer = Some(o);
        self
    }
}

fn fail(msg: impl Into<String>) -> Value {
    json!({"success": false, "error": msg.into()})
}

fn refusal(r: MemoryRefusal) -> Value {
    let mut v = fail(r.error);
    if let Some(e) = r.current_entries {
        v["current_entries"] = json!(e);
    }
    if let Some(u) = r.usage {
        v["usage"] = json!(u);
    }
    v
}

/// Opérations demandées, sous la forme à tableau ou la forme simple (`new_text` : alias).
fn raw_ops(args: &Value) -> Result<Vec<Value>, String> {
    match args.get("operations") {
        Some(Value::Array(a)) => Ok(a.clone()),
        Some(_) => Err("operations must be an array".into()),
        None => Ok(vec![args.clone()]),
    }
}

fn text<'a>(op: &'a Value, key: &str) -> &'a str {
    op.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Texte qui sera écrit : `content`, sinon l'alias `new_text` (carte et écriture partagent ce choix).
fn resolved_content(op: &Value) -> &str {
    let c = text(op, "content");
    if c.trim().is_empty() {
        text(op, "new_text")
    } else {
        c
    }
}

fn parse_op(op: &Value) -> Result<MemoryOp, String> {
    let content = resolved_content(op);
    let old_text = text(op, "old_text");
    match text(op, "action") {
        "add" => {
            if content.trim().is_empty() {
                return Err("content is required for add and patch".into());
            }
            Ok(MemoryOp::Add {
                content: content.into(),
            })
        }
        "patch" => {
            if content.trim().is_empty() {
                return Err("content is required for add and patch".into());
            }
            if old_text.trim().is_empty() {
                return Err("old_text is required for patch and remove".into());
            }
            Ok(MemoryOp::Patch {
                old_text: old_text.into(),
                content: content.into(),
            })
        }
        "remove" => {
            if old_text.trim().is_empty() {
                return Err("old_text is required for patch and remove".into());
            }
            Ok(MemoryOp::Remove {
                old_text: old_text.into(),
            })
        }
        "replace" => {
            if content.trim().is_empty() {
                return Err("content is required for add, patch and replace".into());
            }
            if old_text.trim().is_empty() {
                return Err("old_text is required for patch, replace and remove".into());
            }
            Ok(MemoryOp::Replace {
                old_text: old_text.into(),
                content: content.into(),
            })
        }
        other => Err(format!(
            "unknown action '{other}'; use add, patch, replace or remove"
        )),
    }
}

fn cut(mut s: String, max: usize) -> String {
    if s.len() <= max {
        return s;
    }
    let mut end = max - '…'.len_utf8();
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    s.push('…');
    s
}

#[async_trait::async_trait]
impl Tool for MemoryTool {
    fn name(&self) -> &str {
        "memory"
    }

    fn schema(&self) -> Value {
        let lim = self.store.limits();
        let targets: Vec<&str> = [MemoryTarget::Memory, MemoryTarget::User]
            .into_iter()
            .filter(|t| lim.enabled(*t))
            .map(MemoryTarget::as_str)
            .collect();
        json!({
            "name": "memory",
            "description": "Save durable facts to persistent memory that survive across sessions. Memory is injected into every future session, so keep entries compact and high-signal.\n\nHOW: make ALL your changes to one target in ONE call via an 'operations' array (each item: {action, content?, old_text?}). The batch applies atomically and the char limit is checked only on the FINAL result, so a single call can remove/patch stale entries to free room AND add new ones. The response reports current/limit chars and confirms completion; one batch call finishes the update, so don't repeat it.\n\nWHEN: only for facts that apply to EVERY session regardless of task: who the user is, stable environment facts, standing conventions. Skills are for task procedures.\n\nIF FULL: an add is rejected with the current entries shown. Reissue as ONE batch that removes or shortens enough stale entries and adds the new one together.\n\nTARGETS: 'user' = who the user is (name, role, preferences, style). 'memory' = your notes (environment, conventions, tool quirks, lessons).\n\nSKIP: trivial/obvious info, easily re-discovered facts, raw data dumps, task progress, completed-work logs, temporary TODO state.",
            "parameters": {
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "enum": targets,
                        "description": "Which memory store: 'memory' for personal notes, 'user' for user profile."
                    },
                    "operations": {
                        "type": "array",
                        "description": "Changes applied atomically in one call against the final char budget; a single change is a one-item list.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "action": {"type": "string", "enum": ["add", "patch", "replace", "remove"]},
                                "content": {
                                    "type": "string",
                                    "description": "Required for 'add' and 'patch'. For 'add', the new entry. For 'patch', the text that replaces old_text; the rest of the entry is kept."
                                },
                                "old_text": {
                                    "type": "string",
                                    "description": "REQUIRED for 'patch' and 'remove': text from one entry. 'patch' replaces exactly this span (it must occur once in the entry); 'remove' deletes the whole entry. Omit for 'add'."
                                }
                            },
                            "required": ["action"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["target", "operations"]
            }
        })
    }

    /// Upstream's single-change shape (`action`, `content`, `old_text`, `new_text` at the top
    /// level) becomes a one-item `operations` list, so the card, the checks and the write all see
    /// the same form.
    fn prepare_args(&self, _session: &str, mut args: Value) -> Value {
        if let Value::Object(m) = &mut args {
            if !m.contains_key("operations") && m.contains_key("action") {
                let mut op = serde_json::Map::new();
                for k in ["action", "content", "new_text", "old_text"] {
                    if let Some(v) = m.remove(k) {
                        op.insert(k.to_string(), v);
                    }
                }
                m.insert("operations".into(), Value::Array(vec![Value::Object(op)]));
            }
        }
        args
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        if !self.write_approval {
            return None;
        }
        let target = args
            .get("target")
            .and_then(Value::as_str)
            .and_then(MemoryTarget::parse)
            .map_or("memory", MemoryTarget::as_str);
        let lines: Vec<String> = raw_ops(args)
            .unwrap_or_default()
            .iter()
            .map(|op| {
                let action = text(op, "action");
                let (old, new) = (text(op, "old_text"), resolved_content(op));
                let body = match action {
                    "patch" | "replace" => format!("{old} → {new}"),
                    "remove" => old.to_owned(),
                    _ => new.to_owned(),
                };
                // Une ligne par opération : pas de fausse ligne de carte dans le contenu.
                let body = body.replace(['\n', '\r'], "⏎");
                format!("{action} {target}: {body}")
            })
            .collect();
        Some(ApprovalSpec {
            command: cut(lines.join("\n"), APPROVAL_COMMAND_MAX),
            description: "memory write".into(),
            pattern_key: format!("memory:{target}"),
            allow_session: true,
            allow_permanent: false,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let store = self
            .resolver
            .store_for(&ctx.session_id)
            .await
            .unwrap_or_else(|| self.store.clone());
        let seen = args.clone();
        let v = tokio::task::spawn_blocking(move || run(&store, &args))
            .await
            .map_err(|e| e.to_string())?;
        if let (Some(o), Some(true)) = (&self.observer, v["success"].as_bool()) {
            let target = seen
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or("memory");
            for op in raw_ops(&seen).unwrap_or_default() {
                let action = text(&op, "action");
                let content = if action == "remove" {
                    text(&op, "old_text")
                } else {
                    resolved_content(&op)
                };
                o.written(&ctx.session_id, action, target, content);
            }
        }
        Ok(ToolOutput {
            content: v.to_string(),
            truncated: false,
        })
    }
}

fn run(store: &MemoryStore, args: &Value) -> Value {
    let target = match args.get("target").and_then(Value::as_str) {
        Some(t) => match MemoryTarget::parse(t) {
            Some(t) => t,
            None => return fail("target must be 'memory' or 'user'"),
        },
        None => return fail("target is required"),
    };
    if !store.limits().enabled(target) {
        return fail(format!("target {} is disabled", target.as_str()));
    }
    let raws = match raw_ops(args) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    if raws.len() > MAX_OPERATIONS {
        return fail(format!("at most {MAX_OPERATIONS} operations per call"));
    }
    if raws.is_empty() {
        return fail("operations must not be empty");
    }
    let mut ops = Vec::with_capacity(raws.len());
    for r in &raws {
        match parse_op(r) {
            Ok(o) => ops.push(o),
            Err(e) => return fail(e),
        }
    }
    match store.apply(target, ops) {
        Ok(o) => json!({
            "success": true, "done": true, "target": target.as_str(),
            "usage": o.usage, "entry_count": o.entry_count, "note": NOTE
        }),
        Err(r) => refusal(r),
    }
}
