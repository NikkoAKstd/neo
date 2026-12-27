//! Ce que l'éditeur envoie (les blocs d'un message) et ce qu'il montre (les mises à jour d'une session).

use std::path::Path;

use base64::Engine as _;
use neo_core::AgentEvent;
use neo_store::{MessageRecord, Role};
use serde_json::{json, Value};

use crate::render::summarize_args;
use crate::util::{one_line, truncate};

/// Plus long texte d'un résultat d'outil renvoyé au client.
const MAX_TOOL_TEXT: usize = 4000;
/// Plus long titre d'un appel d'outil.
const MAX_TITLE: usize = 120;

/// La famille d'un outil, pour l'icône du client.
pub fn tool_kind(name: &str) -> &'static str {
    match name {
        "read_file" | "list_dir" | "vision_analyze" | "skill_view" | "skills_list" => "read",
        "search_files" | "code_intel" | "web_search" | "session_search" | "tool_search" => "search",
        "write_file" | "patch_file" => "edit",
        "shell_exec" | "execute_code" | "process" | "cli_run" => "execute",
        "web_fetch" | "web_extract" | "browser" => "fetch",
        "exit_plan_mode" => "switch_mode",
        "clarify" | "todo_list" => "think",
        _ => "other",
    }
}

/// Un message de l'éditeur : son texte, et les octets des images jointes.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    pub images: Vec<Vec<u8>>,
}

/// Lit un `session/prompt` : les blocs `text`, les ressources texte intégrées (annoncées par leur URI), les
/// liens de ressource (leur URI) et les images. L'audio n'est pas pris en charge.
pub fn read_prompt(blocks: &Value) -> Result<Prompt, String> {
    let list = blocks
        .as_array()
        .ok_or("`prompt` must be a list of content blocks")?;
    let mut parts = Vec::new();
    let mut images = Vec::new();
    for b in list {
        match b.get("type").and_then(Value::as_str) {
            Some("text") => parts.push(b["text"].as_str().unwrap_or("").to_owned()),
            Some("image") => {
                let data = b["data"].as_str().unwrap_or("");
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map_err(|_| "the image is not valid base64")?;
                images.push(bytes);
            }
            Some("resource") => {
                let r = &b["resource"];
                match r.get("text").and_then(Value::as_str) {
                    Some(t) => parts.push(format!(
                        "[{}]\n{t}",
                        r.get("uri").and_then(Value::as_str).unwrap_or("resource")
                    )),
                    None => return Err("a binary resource is not supported".into()),
                }
            }
            Some("resource_link") => parts.push(format!(
                "[file: {}]",
                b.get("uri").and_then(Value::as_str).unwrap_or("?")
            )),
            Some(other) => {
                return Err(format!(
                    "content block {:?} is not supported (text, images and resources only)",
                    other.chars().take(20).collect::<String>()
                ))
            }
            None => return Err("a content block needs a `type`".into()),
        }
    }
    let text = parts.join("\n\n");
    if text.trim().is_empty() && images.is_empty() {
        return Err("the prompt is empty".into());
    }
    Ok(Prompt { text, images })
}

pub fn text(t: &str) -> Value {
    json!({"type": "text", "text": t})
}

/// Un morceau de message, de la personne ou de l'agent.
pub fn chunk(kind: &str, t: &str) -> Value {
    json!({"sessionUpdate": kind, "content": text(t)})
}

/// Ce que fait un appel d'outil, en une ligne.
pub fn title(name: &str, args: &Value) -> String {
    let path = args["path"].as_str();
    let t = match (name, path) {
        ("shell_exec", _) => args["command"].as_str().unwrap_or(name).to_owned(),
        ("read_file", Some(p)) => format!("Read {p}"),
        ("write_file", Some(p)) => format!("Write {p}"),
        ("patch_file", Some(p)) => format!("Edit {p}"),
        // Les arguments de ces deux outils sont des structures : leur JSON ne dit rien à la personne.
        ("clarify", _) => match args["questions"][0]["question"].as_str() {
            Some(q) => format!("Ask: {q}"),
            None => "Ask a question".to_owned(),
        },
        (neo_core::fan_out::TOOL, _) => format!("Start {}", neo_core::fan_out::NAME),
        _ => format!("{name} {}", summarize_args(args)),
    };
    truncate(&one_line(t.trim()), MAX_TITLE)
}

/// Le début d'un appel d'outil. `folder` : le dossier ouvert, pour que l'éditeur suive les fichiers touchés.
pub fn tool_call(id: &str, name: &str, args: &Value, folder: Option<&Path>) -> Value {
    let mut v = json!({
        "sessionUpdate": "tool_call", "toolCallId": id, "title": title(name, args),
        "kind": tool_kind(name), "status": "in_progress", "rawInput": args
    });
    if let (Some(folder), Some(p)) = (folder, args["path"].as_str()) {
        let mut at = json!({"path": folder.join(p)});
        if let Some(line) = args["offset"].as_u64() {
            at["line"] = json!(line);
        }
        v["locations"] = json!([at]);
    }
    v
}

/// La fin d'un appel. `shown` : l'éditeur montre déjà un diff ou un terminal, que le texte remplacerait.
pub fn tool_end(id: &str, result: &str, error: bool, shown: bool) -> Value {
    let mut v = json!({
        "sessionUpdate": "tool_call_update", "toolCallId": id,
        "status": if error { "failed" } else { "completed" }
    });
    if error || !shown {
        v["content"] =
            json!([{"type": "content", "content": text(&truncate(result, MAX_TOOL_TEXT))}]);
    }
    v
}

/// Un événement du noyau en mise à jour `session/update` (`None` : rien à montrer).
pub fn update_for(ev: &AgentEvent, folder: Option<&Path>, shown: bool) -> Option<Value> {
    Some(match ev {
        AgentEvent::MessageDelta(t) if !t.is_empty() => chunk("agent_message_chunk", t),
        AgentEvent::ReasoningDelta(t) if !t.is_empty() => chunk("agent_thought_chunk", t),
        AgentEvent::ToolStart {
            tool_id,
            name,
            args,
        } => tool_call(tool_id, name, args, folder),
        AgentEvent::ToolComplete {
            tool_id,
            result,
            error,
            ..
        } => tool_end(tool_id, result, *error, shown),
        _ => return None,
    })
}

/// Le plan de travail que montre l'éditeur, depuis le résultat de `todo_list`.
pub fn plan_of(result: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(result).ok()?;
    let entries: Vec<Value> = v["todos"]
        .as_array()?
        .iter()
        .filter(|t| t["status"] != "cancelled")
        .map(|t| {
            let status = match t["status"].as_str() {
                Some("in_progress") => "in_progress",
                Some("completed") => "completed",
                _ => "pending",
            };
            json!({"content": t["content"], "priority": "medium", "status": status})
        })
        .collect();
    Some(json!({"sessionUpdate": "plan", "entries": entries}))
}

/// Une conversation enregistrée, telle que l'éditeur l'aurait vue passer.
pub fn replay(rows: &[MessageRecord], folder: Option<&Path>) -> Vec<Value> {
    let mut out = Vec::new();
    for m in rows
        .iter()
        .filter(|m| m.display_kind.as_deref() != Some("hidden"))
    {
        let said = !m.content.trim().is_empty();
        match m.role {
            Role::User if said => out.push(chunk("user_message_chunk", &m.content)),
            Role::Assistant => {
                if said {
                    // Deux réponses de suite (un rapport caché entre elles) restent deux paragraphes.
                    let after_text = out
                        .last()
                        .is_some_and(|u: &Value| u["sessionUpdate"] == "agent_message_chunk");
                    let content = match after_text {
                        true => format!("\n\n{}", m.content),
                        false => m.content.clone(),
                    };
                    out.push(chunk("agent_message_chunk", &content));
                }
                let calls: Vec<Value> = m
                    .tool_calls_json
                    .as_deref()
                    .and_then(|j| serde_json::from_str(j).ok())
                    .unwrap_or_default();
                for c in &calls {
                    let f = if c["function"].is_object() {
                        &c["function"]
                    } else {
                        c
                    };
                    let args = match &f["arguments"] {
                        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
                        v => v.clone(),
                    };
                    if let (Some(id), Some(name)) = (c["id"].as_str(), f["name"].as_str()) {
                        out.push(tool_call(id, name, &args, folder));
                    }
                }
            }
            Role::Tool => {
                if let Some(id) = &m.tool_call_id {
                    out.push(tool_end(id, &m.content, false, false));
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_blocks_become_text_and_unsupported_ones_are_refused() {
        let ok = json!([
            {"type": "text", "text": "fix this"},
            {"type": "resource", "resource": {"uri": "file:///a.rs", "text": "fn a() {}"}},
            {"type": "resource_link", "uri": "file:///b.rs", "name": "b"},
            {"type": "image", "data": "aGk=", "mimeType": "image/png"}
        ]);
        let p = read_prompt(&ok).unwrap();
        assert!(
            p.text.starts_with("fix this")
                && p.text.contains("[file:///a.rs]\nfn a() {}")
                && p.text.contains("[file: file:///b.rs]")
        );
        assert_eq!(p.images, [b"hi".to_vec()]);
        assert!(read_prompt(&json!([{"type": "image", "data": "é"}])).is_err());
        assert!(read_prompt(&json!([{"type": "audio", "data": "aGk="}])).is_err());
        assert!(read_prompt(&json!([{"type": "text", "text": "  "}])).is_err());
        assert!(read_prompt(&json!("nope")).is_err());
    }

    #[test]
    fn events_map_to_updates() {
        let update = |ev: AgentEvent| update_for(&ev, Some(Path::new("/p")), false);
        let u = update(AgentEvent::MessageDelta("hi".into())).unwrap();
        assert_eq!(u["sessionUpdate"], "agent_message_chunk");
        let start = |name: &str, args: Value| AgentEvent::ToolStart {
            tool_id: "t1".into(),
            name: name.into(),
            args,
        };
        let u = update(start("shell_exec", json!({"command": "ls"}))).unwrap();
        assert_eq!(
            (u["kind"].as_str(), u["status"].as_str()),
            (Some("execute"), Some("in_progress"))
        );
        assert_eq!(u["title"], "ls");
        let u = update(start("read_file", json!({"path": "a.rs", "offset": 4}))).unwrap();
        assert_eq!(u["locations"], json!([{"path": "/p/a.rs", "line": 4}]));
        let done = tool_end("t1", &"x".repeat(10_000), true, true);
        assert_eq!(done["status"], "failed");
        let t = &done["content"][0]["content"]["text"];
        assert!(t.as_str().unwrap().len() < 4100);
        // A diff or a terminal on screen is not replaced by text.
        assert!(tool_end("t1", "ok", false, true)["content"].is_null());
        assert!(update(AgentEvent::Compacting).is_none());
        assert!(update(AgentEvent::MessageDelta(String::new())).is_none());
    }

    #[test]
    fn the_task_list_becomes_the_plan_of_the_editor() {
        let v = json!({"todos": [
            {"id": "1", "content": "a", "status": "completed"},
            {"id": "2", "content": "b", "status": "cancelled"},
            {"id": "3", "content": "c", "status": "pending"}
        ]});
        let p = plan_of(&v.to_string()).unwrap();
        assert_eq!(p["entries"].as_array().unwrap().len(), 2);
        assert_eq!(p["entries"][0]["status"], "completed");
        assert!(plan_of("not a list").is_none());
    }
}
