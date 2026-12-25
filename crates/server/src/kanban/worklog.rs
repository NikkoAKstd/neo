//! Journal d'un worker : le texte de ses tours, relu depuis les sessions de ses runs
//! (`GET /tasks/{id}/log`). Upstream lit le fichier stdout/stderr du sous-processus ; ici un worker est
//! un tour d'agent, donc le journal est la transcription de sa session : message de départ, réponses,
//! appels d'outils et leurs résultats (chacun borné), run par run.

use neo_store::{KanbanRun, MessageOrder, MessageRecord, SessionId, Store};
use serde_json::Value;

/// Octets de transcription gardés au plus (les plus récents), quelle que soit `tail`.
pub const MAX_LOG_BYTES: usize = 2 * 1024 * 1024;
/// Longueur maximale du texte d'un message ou d'un résultat d'outil dans le journal.
const MAX_ENTRY_CHARS: usize = 8 * 1024;
const PAGE: u32 = 200;

fn cut(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_owned();
    }
    let head: String = s.chars().take(max).collect();
    format!("{head}\u{2026} [{} more chars]", n - max)
}

fn when(secs: i64) -> String {
    use chrono::TimeZone;
    chrono::Utc
        .timestamp_opt(secs, 0)
        .single()
        .map_or_else(String::new, |t| {
            t.format("%Y-%m-%d %H:%M:%S UTC").to_string()
        })
}

/// `name(args)` of each call of an assistant row.
fn calls(json: &str) -> Vec<String> {
    let Ok(Value::Array(v)) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    v.iter()
        .map(|c| {
            let f = &c["function"];
            let name = f["name"].as_str().unwrap_or("?");
            let args = f["arguments"].as_str().unwrap_or("");
            format!("{name}({})", cut(args, 1000))
        })
        .collect()
}

fn entry(m: &MessageRecord) -> String {
    let hidden = if m.display_kind.as_deref() == Some("hidden") {
        " (hidden)"
    } else {
        ""
    };
    let cut_note = if m.interrupted { " (interrupted)" } else { "" };
    let mut out = String::new();
    let body = cut(m.content.trim(), MAX_ENTRY_CHARS);
    match m.role.as_str() {
        "tool" => {
            out.push_str(&format!("[tool result{}]\n{body}\n", id_note(m)));
        }
        role => {
            if !body.is_empty() {
                out.push_str(&format!("[{role}{hidden}{cut_note}]\n{body}\n"));
            }
            for c in m.tool_calls_json.as_deref().map(calls).unwrap_or_default() {
                out.push_str(&format!("[tool call] {c}\n"));
            }
        }
    }
    out
}

fn id_note(m: &MessageRecord) -> String {
    m.tool_call_id
        .as_deref()
        .map(|i| format!(" {}", cut(i, 40)))
        .unwrap_or_default()
}

async fn run_section(store: &Store, run: &KanbanRun) -> Option<String> {
    let sid = SessionId(run.session_id.clone()?);
    let mut out = format!(
        "=== run {} \u{b7} {} \u{b7} started {} \u{b7} {} ===\n",
        run.id,
        run.profile.as_deref().unwrap_or("unknown"),
        when(run.started_at),
        run.outcome.as_deref().unwrap_or(&run.status),
    );
    let mut offset = 0u32;
    loop {
        let page = store
            .messages_page(&sid, PAGE, offset, MessageOrder::Oldest)
            .await
            .ok()?;
        for m in &page.rows {
            out.push_str(&entry(m));
        }
        offset += page.rows.len() as u32;
        if page.rows.is_empty() || i64::from(offset) >= page.total {
            break;
        }
    }
    if let Some(e) = run.error.as_deref().filter(|e| !e.is_empty()) {
        out.push_str(&format!("[run error] {e}\n"));
    }
    Some(out)
}

/// The transcript of every run of the task that has a session; `None` when none ever started.
pub async fn transcript(store: &Store, runs: &[KanbanRun]) -> Option<String> {
    let mut parts = Vec::new();
    for r in runs {
        if let Some(s) = run_section(store, r).await {
            parts.push(s);
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("\n"))
}

/// The last `tail` bytes of `text` (on a character boundary), and whether something was cut.
/// Without `tail`, the log is still bounded by [`MAX_LOG_BYTES`].
pub fn tail_of(text: &str, tail: Option<usize>) -> (String, bool) {
    let want = tail.unwrap_or(MAX_LOG_BYTES).min(MAX_LOG_BYTES);
    if text.len() <= want {
        return (text.to_owned(), false);
    }
    let mut start = text.len() - want;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    (text[start..].to_owned(), true)
}
