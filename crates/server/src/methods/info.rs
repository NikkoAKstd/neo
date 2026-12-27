//! The `info` object of `session.create` / `session.resume` / `session.info`.
//!
//! Keys follow the recordings (`session_list_resume_title.jsonl:10,31`). Tools
//! and skills are empty (no tools yet); values that describe Python-side
//! features this server does not have take their neutral value.

use neo_store::{SessionRecord, SessionUsage};
use serde_json::{json, Value};

/// Recorded `desktop_contract` version.
pub const DESKTOP_CONTRACT: u32 = 8;

/// Recorded `release_date` (the Python server's release; static here).
pub const RELEASE_DATE: &str = "2026.9.24";

/// The `tools` map (category -> names, as recorded in `session.info`) of the
/// tools frozen in a session's `tools_json`. Empty when it has none.
fn tools_info(tools_json: &str) -> Value {
    let names: Vec<String> = serde_json::from_str(tools_json).unwrap_or_default();
    let mut map = serde_json::Map::new();
    for name in names {
        let category = match name.as_str() {
            "read_file" | "list_dir" | "search_files" | "code_intel" | "write_file"
            | "patch_file" | "checkpoint" => "file",
            "shell_exec" | "process" => "terminal",
            "web_search" | "web_fetch" | "web_extract" | "x_search" | "browser" => "web",
            "computer" => "computer",
            "vision_analyze" => "vision",
            "image_generate" => "image_gen",
            "video_generate" => "video_gen",
            "text_to_speech" => "tts",
            "execute_code" => "code_execution",
            "clarify" => "clarify",
            "delegate_task" | "explore" | "fan_out" | "workflow" => "delegation",
            _ => "other",
        };
        map.entry(category)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .expect("array")
            .push(Value::String(name));
    }
    Value::Object(map)
}

/// Percentage of the window used, one decimal, capped at 100.
pub fn context_percent(used: u64, window: u64) -> f64 {
    if window == 0 {
        return 0.0;
    }
    ((used as f64 / window as f64 * 1000.0).round() / 10.0).min(100.0)
}

/// The `usage` object of `session.info`: the totals of the session (recorded keys). Once the
/// provider reported a call it also carries the context gauge (`context_used` is the last
/// request's `prompt_tokens`).
pub fn usage_json(model: &str, u: &SessionUsage, window: u64) -> Value {
    let mut v = json!({
        "model": model,
        "input": u.input, "output": u.output, "reasoning": 0,
        "prompt": u.input, "completion": u.output, "total": u.input + u.output,
        "cache_read": u.cached,
        "calls": u.calls, "compressions": u.compressions, "active_subagents": 0,
    });
    if u.calls > 0 {
        v["context_used"] = json!(u.last_prompt);
        v["context_max"] = json!(window);
        v["context_percent"] = json!(context_percent(u.last_prompt, window));
        v["context_source"] = json!("provider_usage");
        v["context_estimated"] = json!(false);
    }
    v
}

/// `info` of a freshly created session (recorded: stream.jsonl:6, `lazy: true`).
pub fn created_info(rec: &SessionRecord) -> Value {
    json!({
        "model": rec.model,
        "tools": tools_info(&rec.tools_json),
        "skills": {},
        "cwd": rec.cwd.clone().unwrap_or_default(),
        "branch": "",
        "project": null,
        "lazy": true,
        "desktop_contract": DESKTOP_CONTRACT,
        "profile_name": rec.profile,
    })
}

/// Full runtime snapshot (`session.resume` result, `session.info` event).
/// `yolo` : le yolo de la session (jamais persisté) ; `approval_mode` : `approvals.mode`
/// (`manual`, `smart` ou `off`).
pub fn session_info(
    rec: &SessionRecord,
    running: bool,
    turn_started_at: Option<f64>,
    yolo: bool,
    approval_mode: &str,
    usage: Value,
) -> Value {
    json!({
        "model": rec.model,
        "provider": "custom",
        "reasoning_effort": "",
        "reasoning_effort_wire": "",
        "service_tier": "",
        "fast": false,
        "yolo": yolo,
        "approval_mode": approval_mode,
        "tools": tools_info(&rec.tools_json),
        "skills": {},
        "cwd": rec.cwd.clone().unwrap_or_default(),
        "branch": "",
        "project": null,
        "terminal_backend": "local",
        "personality": "",
        "running": running,
        "turn_started_at": turn_started_at,
        "title": rec.title.clone().unwrap_or_default(),
        "stored_session_id": rec.id.0,
        "desktop_contract": DESKTOP_CONTRACT,
        "version": "unknown",
        "release_date": RELEASE_DATE,
        "update_behind": null,
        "update_command": "",
        "usage": usage,
        "profile_name": rec.profile,
        "mcp_servers": [],
        "system_prompt": rec.system_prompt,
    })
}
