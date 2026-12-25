//! `todo_list`: the task list of a session, like upstream's `tools/todo_tool.py`.
//! One tool: pass `todos` to write (replace, or `merge` by id), omit it to read; every call
//! returns the whole list with a revision and a summary. The list is kept in the database with
//! the session (it survives a restart and a context compression). It touches nothing outside the
//! session, so it never asks for approval.

use std::sync::Arc;

use neo_core::{ApprovalSpec, Question, Tool, ToolCtx, ToolOutput, TurnInteraction};
use neo_store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const TOOL_NAME: &str = "todo_list";

const STATUSES: [&str; 4] = ["pending", "in_progress", "completed", "cancelled"];
const MAX_CONTENT_CHARS: usize = 4000;
const MAX_ITEMS: usize = 256;
const MARKER: &str = "… [truncated]";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub content: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

fn cap(content: &str) -> String {
    if content.chars().count() <= MAX_CONTENT_CHARS {
        return content.to_owned();
    }
    let keep = MAX_CONTENT_CHARS - MARKER.chars().count();
    format!("{}{MARKER}", content.chars().take(keep).collect::<String>())
}

fn text(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string().trim_matches('"').trim().to_owned(),
    }
}

/// One item as the model wrote it, normalised (placeholders when something is missing).
fn validate(v: &Value) -> Item {
    if !v.is_object() {
        return Item {
            id: "?".into(),
            content: "(invalid item)".into(),
            status: "pending".into(),
            parent: None,
        };
    }
    let id = Some(text(v, "id"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "?".into());
    let content = text(v, "content");
    let status = text(v, "status").to_lowercase();
    let parent = Some(text(v, "parent")).filter(|p| !p.is_empty() && *p != id);
    Item {
        content: if content.is_empty() {
            "(no description)".into()
        } else {
            cap(&content)
        },
        status: if STATUSES.contains(&status.as_str()) {
            status
        } else {
            "pending".into()
        },
        parent,
        id,
    }
}

/// Duplicate ids collapse to the last occurrence, kept in its position.
fn dedupe(todos: &[Value]) -> Vec<&Value> {
    let mut last: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (i, t) in todos.iter().enumerate() {
        let key = if t.is_object() {
            text(t, "id")
        } else {
            format!("__invalid_{i}")
        };
        last.insert(if key.is_empty() { "?".into() } else { key }, i);
    }
    let mut idx: Vec<usize> = last.into_values().collect();
    idx.sort_unstable();
    idx.into_iter().map(|i| &todos[i]).collect()
}

/// Lifts the in-progress step ahead of an earlier pending placeholder (flat lists only).
fn normalize_order(mut items: Vec<Item>) -> Vec<Item> {
    if items.iter().any(|i| i.parent.is_some()) {
        return items;
    }
    let Some(active) = items.iter().position(|i| i.status == "in_progress") else {
        return items;
    };
    if let Some(first_pending) = items[..active].iter().position(|i| i.status == "pending") {
        let it = items.remove(active);
        items.insert(first_pending, it);
    }
    items
}

/// Drops dangling parent references and breaks cycles (such items become roots).
fn sanitize_parents(items: &mut [Item]) {
    let ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
    for it in items.iter_mut() {
        if it.parent.as_ref().is_some_and(|p| !ids.contains(p)) {
            it.parent = None;
        }
    }
    let parent_of: std::collections::HashMap<String, Option<String>> = items
        .iter()
        .map(|i| (i.id.clone(), i.parent.clone()))
        .collect();
    for it in items.iter_mut() {
        let mut seen = vec![it.id.clone()];
        let mut node = it.parent.clone();
        while let Some(p) = node {
            if seen.contains(&p) {
                it.parent = None;
                break;
            }
            seen.push(p.clone());
            node = parent_of.get(&p).cloned().flatten();
        }
    }
}

fn merge(items: &mut Vec<Item>, todos: &[Value]) {
    for t in dedupe(todos) {
        let id = if t.is_object() {
            text(t, "id")
        } else {
            String::new()
        };
        if id.is_empty() {
            continue; // cannot merge without an id
        }
        match items.iter_mut().find(|i| i.id == id) {
            None => items.push(validate(t)),
            Some(cur) => {
                let content = text(t, "content");
                if !content.is_empty() {
                    cur.content = cap(&content);
                }
                let status = text(t, "status").to_lowercase();
                if STATUSES.contains(&status.as_str()) {
                    cur.status = status;
                }
                if t.get("parent").is_some() {
                    let p = text(t, "parent");
                    cur.parent = (!p.is_empty() && p != cur.id).then_some(p);
                }
            }
        }
    }
    *items = normalize_order(std::mem::take(items));
}

/// The list after a write (`merge` or replace); `todos` is what the model sent.
pub fn write(before: &[Item], todos: &[Value], merge_mode: bool) -> Vec<Item> {
    let mut items = if merge_mode {
        let mut v = before.to_vec();
        merge(&mut v, todos);
        v
    } else {
        normalize_order(dedupe(todos).into_iter().map(validate).collect())
    };
    items.truncate(MAX_ITEMS);
    sanitize_parents(&mut items);
    items
}

fn summary(items: &[Item]) -> Value {
    let mut s = json!({"total": items.len()});
    for st in STATUSES {
        s[st] = json!(items.iter().filter(|i| i.status == st).count());
    }
    s
}

/// `qid` of the card that asks the user to validate a plan (a `clarify` card the app recognises).
pub const REVIEW_QID: &str = "plan_review";
/// Most steps and longest step shown on the card (the stored list is not cut).
const REVIEW_MAX_STEPS: usize = 100;
const REVIEW_MAX_CHARS: usize = 600;
/// Longest comment a refusal carries back to the model.
const MAX_COMMENT_CHARS: usize = 1000;

pub struct TodoTool {
    store: Store,
    /// Asks the user (the same instance as the `clarify` tool). `None`: no plan can be validated.
    interaction: Option<Arc<dyn TurnInteraction>>,
}

impl TodoTool {
    pub fn new(store: Store) -> TodoTool {
        TodoTool {
            store,
            interaction: None,
        }
    }

    /// Lets the tool ask the user to validate a plan, for the sessions that turned `plan_review` on.
    pub fn with_interaction(mut self, interaction: Arc<dyn TurnInteraction>) -> TodoTool {
        self.interaction = Some(interaction);
        self
    }
}

/// A write needs the user's eye when it adds, removes or rewords a step, or moves one under another:
/// a plain status change (the agent ticking steps off) does not, and neither does emptying the list.
pub fn needs_review(before: &[Item], after: &[Item]) -> bool {
    fn shape(v: &[Item]) -> Vec<(&str, &str, Option<&str>)> {
        let mut s: Vec<_> = v
            .iter()
            .map(|i| (i.id.as_str(), i.content.as_str(), i.parent.as_deref()))
            .collect();
        s.sort_unstable();
        s
    }
    !after.is_empty() && shape(before) != shape(after)
}

/// What the user decided on the card.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Accept,
    /// The user's own list (raw items, normalised like any write).
    Edit(Vec<Value>),
    Reject(String),
}

/// Reads the answer of a `plan_review` card: a plain word (`accept`, `reject`) or an object
/// `{decision: accept|edit|reject, steps?, comment?}`.
pub fn parse_verdict(answer: &str) -> Result<Verdict, String> {
    let a = answer.trim();
    match a.to_lowercase().as_str() {
        "accept" | "accepter" | "yes" | "ok" => return Ok(Verdict::Accept),
        "reject" | "refuser" | "no" => return Ok(Verdict::Reject(String::new())),
        _ => {}
    }
    let v: Value = serde_json::from_str(a).map_err(|_| "unreadable answer".to_owned())?;
    match v.get("decision").and_then(Value::as_str) {
        Some("accept") => Ok(Verdict::Accept),
        Some("reject") => {
            let c = v
                .get("comment")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            Ok(Verdict::Reject(c.chars().take(MAX_COMMENT_CHARS).collect()))
        }
        Some("edit") => match v.get("steps") {
            Some(Value::Array(steps)) if !steps.is_empty() && steps.len() <= MAX_ITEMS => {
                Ok(Verdict::Edit(steps.clone()))
            }
            _ => Err("an edited plan needs a non-empty list of steps".to_owned()),
        },
        _ => Err("unknown decision".to_owned()),
    }
}

/// The card's question: the plan as the user is asked to read it (bounded; the stored list is whole).
fn review_question(after: &[Item], first: bool) -> Question {
    let steps: Vec<Value> = after
        .iter()
        .take(REVIEW_MAX_STEPS)
        .map(|i| {
            let mut it = i.clone();
            if it.content.chars().count() > REVIEW_MAX_CHARS {
                it.content = it
                    .content
                    .chars()
                    .take(REVIEW_MAX_CHARS)
                    .collect::<String>()
                    + "…";
            }
            json!(it)
        })
        .collect();
    Question {
        qid: REVIEW_QID.into(),
        question: json!({"steps": steps, "total": after.len(), "first": first}).to_string(),
        choices: vec!["accept".into(), "edit".into(), "reject".into()],
        multi_select: false,
    }
}

#[async_trait::async_trait]
impl Tool for TodoTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": TOOL_NAME,
            "description": "Track a task list for multi-step work (3+ steps). Use it for complex \
                tasks or when the user gives several tasks. For 'all N items' tasks, enumerate every \
                instance as its own item so none is dropped. Call with no parameters to read the \
                current list. List order is priority. Only ONE item in_progress at a time. Break \
                large phases into subtasks via `parent`. Mark an item completed only after the work \
                is verified done, never on intent; if something fails, cancel it and add a revised \
                item. Always returns the full current list.",
            "parameters": {
                "type": "object",
                "properties": {
                    "todos": {
                        "type": "array",
                        "description": "Task items to write.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": {"type": "string"},
                                "content": {"type": "string", "description": "Task description"},
                                "status": {"type": "string", "enum": STATUSES},
                                "parent": {"type": "string", "description": "Optional id of another item, making this a nested subtask."}
                            },
                            "required": ["id", "content", "status"]
                        }
                    },
                    "merge": {"type": "boolean", "description": "true: update existing items by id, add new ones. false (default): replace the entire list with a fresh plan."}
                },
                "required": []
            }
        })
    }

    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let stored = self
            .store
            .todo_get(&ctx.session_id)
            .await
            .map_err(|_| "the task list could not be read".to_owned())?;
        let before: Vec<Item> = serde_json::from_str(&stored.items_json).unwrap_or_default();
        let todos = match args.get("todos") {
            None | Some(Value::Null) => None,
            // Models sometimes send a JSON string instead of a list.
            Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
                Ok(Value::Array(a)) => Some(a),
                _ => {
                    return Err("todos must be a list of objects, got an unparseable string".into())
                }
            },
            Some(Value::Array(a)) => Some(a.clone()),
            Some(_) => return Err("todos must be a list".into()),
        };
        let merge_mode = match args.get("merge") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("invalid arguments: `merge` must be a boolean".into()),
        };
        let (items, revision, review) = match todos {
            None => (before, stored.revision, None),
            Some(t) => {
                let mut after = write(&before, &t, merge_mode);
                let mut review = None;
                // A session that asked to validate its plans: the user decides BEFORE anything is written.
                let wants = self
                    .store
                    .session_plan_review(&neo_store::SessionId(ctx.session_id.clone()))
                    .await
                    .unwrap_or(false);
                if wants && needs_review(&before, &after) {
                    let Some(i) = &self.interaction else {
                        return Err(
                            "plan validation is on but no client can answer; nothing was written"
                                .into(),
                        );
                    };
                    let q = review_question(&after, before.is_empty());
                    let answers = i
                        .clarify(&ctx.session_id, vec![q], &ctx.cancel)
                        .await
                        .map_err(|e| {
                            format!("the plan could not be validated ({e}); nothing was written")
                        })?;
                    let answer = answers.first().map(String::as_str).unwrap_or("");
                    match parse_verdict(answer) {
                        Ok(Verdict::Accept) => review = Some("accepted"),
                        Ok(Verdict::Edit(steps)) => {
                            after = write(&before, &steps, false);
                            review = Some("edited");
                        }
                        Ok(Verdict::Reject(comment)) => {
                            return Err(if comment.is_empty() {
                                "the user rejected this plan. Nothing was written; do not run it. Revise it or ask what they want.".into()
                            } else {
                                format!("the user rejected this plan: {comment} Nothing was written; do not run it. Revise it or ask what they want.")
                            });
                        }
                        Err(e) => {
                            return Err(format!(
                                "the plan could not be validated ({e}); nothing was written"
                            ));
                        }
                    }
                }
                let json = serde_json::to_string(&after).map_err(|e| e.to_string())?;
                let rev = self
                    .store
                    .todo_set(&ctx.session_id, &json, after != before)
                    .await
                    .map_err(|_| "the task list could not be saved".to_owned())?;
                (after, rev, review)
            }
        };
        let mut out = json!({"todos": items, "revision": revision, "summary": summary(&items)});
        match review {
            Some("edited") => {
                out["review"] = json!("edited");
                out["note"] = json!("The user edited the plan: follow the plan as it now stands.");
            }
            Some(r) => out["review"] = json!(r),
            None => {}
        }
        Ok(ToolOutput {
            content: out.to_string(),
            truncated: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<Value> {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn replace_validates_dedupes_and_orders() {
        let t = v(r#"[{"id":"a","content":"x","status":"pending"},
                      {"id":"b","content":"y","status":"in_progress"},
                      {"id":"a","content":"x2","status":"bogus"},
                      7, {"content":"no id"}]"#);
        let items = write(&[], &t, false);
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        // `a` kept at its LAST position; the in-progress item is lifted before the first pending.
        assert_eq!(ids, ["b", "a", "?", "?"].map(|s| s)[..ids.len()].to_vec());
        assert_eq!(items[1].content, "x2");
        assert_eq!(items[1].status, "pending");
        assert!(items.iter().any(|i| i.content == "(invalid item)"));
        assert!(items.iter().any(|i| i.content == "no id"));
    }

    #[test]
    fn merge_updates_only_the_fields_given_and_appends_new_ones() {
        let base = write(
            &[],
            &v(r#"[{"id":"a","content":"x","status":"pending"}]"#),
            false,
        );
        let m = write(
            &base,
            &v(
                r#"[{"id":"a","status":"completed"},{"id":"b","content":"new","status":"pending"},{"content":"skipped"}]"#,
            ),
            true,
        );
        assert_eq!(m.len(), 2);
        assert_eq!(
            (m[0].content.as_str(), m[0].status.as_str()),
            ("x", "completed")
        );
        assert_eq!(m[1].id, "b");
    }

    #[test]
    fn parents_are_sanitised_and_content_is_capped() {
        let items = write(
            &[],
            &v(
                r#"[{"id":"a","content":"x","status":"pending","parent":"b"},
                   {"id":"b","content":"y","status":"pending","parent":"a"},
                   {"id":"c","content":"z","status":"pending","parent":"ghost"},
                   {"id":"d","content":"w","status":"pending","parent":"d"}]"#,
            ),
            false,
        );
        assert!(
            items.iter().filter(|i| i.parent.is_some()).count() <= 1,
            "{items:?}"
        );
        assert!(items[2].parent.is_none() && items[3].parent.is_none());
        let long = "é".repeat(MAX_CONTENT_CHARS + 50);
        let items = write(
            &[],
            &[json!({"id":"a","content":long,"status":"pending"})],
            false,
        );
        assert_eq!(items[0].content.chars().count(), MAX_CONTENT_CHARS);
        assert!(items[0].content.ends_with(MARKER));
    }

    #[test]
    fn the_list_is_bounded() {
        let many: Vec<Value> = (0..300)
            .map(|i| json!({"id": i.to_string(), "content": "t", "status": "pending"}))
            .collect();
        assert_eq!(write(&[], &many, false).len(), MAX_ITEMS);
    }

    fn item(id: &str, content: &str, status: &str, parent: Option<&str>) -> Item {
        Item {
            id: id.into(),
            content: content.into(),
            status: status.into(),
            parent: parent.map(str::to_owned),
        }
    }

    #[test]
    fn a_plan_needs_review_when_steps_change_not_when_they_are_ticked_off() {
        let a = vec![
            item("1", "read", "in_progress", None),
            item("2", "write", "pending", None),
        ];
        // The first plan.
        assert!(needs_review(&[], &a));
        // Statuses only (and the reorder they cause): no.
        let ticked = vec![
            item("2", "write", "in_progress", None),
            item("1", "read", "completed", None),
        ];
        assert!(!needs_review(&a, &ticked));
        // A new step, a removed one, a reworded one, a moved one: yes.
        let mut more = a.clone();
        more.push(item("3", "test", "pending", None));
        assert!(needs_review(&a, &more));
        assert!(needs_review(&more, &a));
        assert!(needs_review(
            &a,
            &[
                item("1", "read", "in_progress", None),
                item("2", "write the CSV", "pending", None)
            ]
        ));
        assert!(needs_review(
            &a,
            &[
                item("1", "read", "in_progress", None),
                item("2", "write", "pending", Some("1"))
            ]
        ));
        // Emptying the list leaves nothing to run.
        assert!(!needs_review(&a, &[]));
        assert!(!needs_review(&[], &[]));
    }

    #[test]
    fn verdicts_are_read_strictly() {
        assert_eq!(parse_verdict("accept"), Ok(Verdict::Accept));
        assert_eq!(parse_verdict(" Accepter "), Ok(Verdict::Accept));
        assert_eq!(parse_verdict("reject"), Ok(Verdict::Reject(String::new())));
        assert_eq!(
            parse_verdict(r#"{"decision":"accept"}"#),
            Ok(Verdict::Accept)
        );
        assert_eq!(
            parse_verdict(r#"{"decision":"reject","comment":"too broad"}"#),
            Ok(Verdict::Reject("too broad".into()))
        );
        let long = "x".repeat(5000);
        let Ok(Verdict::Reject(c)) =
            parse_verdict(&format!(r#"{{"decision":"reject","comment":"{long}"}}"#))
        else {
            panic!("reject")
        };
        assert_eq!(c.chars().count(), MAX_COMMENT_CHARS);
        let Ok(Verdict::Edit(steps)) = parse_verdict(
            r#"{"decision":"edit","steps":[{"id":"1","content":"a","status":"pending"}]}"#,
        ) else {
            panic!("edit")
        };
        assert_eq!(steps.len(), 1);
        // Refused: an edit without steps, an unknown decision, garbage.
        assert!(parse_verdict(r#"{"decision":"edit"}"#).is_err());
        assert!(parse_verdict(r#"{"decision":"edit","steps":[]}"#).is_err());
        assert!(parse_verdict(r#"{"decision":"maybe"}"#).is_err());
        assert!(parse_verdict("whatever").is_err());
        assert!(parse_verdict("").is_err());
    }

    #[test]
    fn the_card_question_is_bounded_and_readable() {
        let items: Vec<Item> = (0..150)
            .map(|i| item(&i.to_string(), &"é".repeat(900), "pending", None))
            .collect();
        let q = review_question(&items, true);
        assert_eq!(q.qid, REVIEW_QID);
        assert_eq!(q.choices, ["accept", "edit", "reject"]);
        let v: Value = serde_json::from_str(&q.question).unwrap();
        assert_eq!(v["steps"].as_array().unwrap().len(), REVIEW_MAX_STEPS);
        assert_eq!(v["total"], 150);
        assert_eq!(v["first"], true);
        assert!(v["steps"][0]["content"].as_str().unwrap().chars().count() <= REVIEW_MAX_CHARS + 1);
    }
}
