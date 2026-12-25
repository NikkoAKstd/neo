//! Les pilotes : la ligne de commande d'un harnais et la traduction de sa sortie JSON ligne à ligne.

use neo_store::config::{
    PROVIDER_KIND_ENGINE_CLAUDE, PROVIDER_KIND_ENGINE_CODEX, PROVIDER_KIND_ENGINE_COPILOT,
    PROVIDER_KIND_ENGINE_KIMI, PROVIDER_KIND_ENGINE_OPENCODE,
};
use serde_json::{json, Value};

/// Ce que dit un harnais, dans la langue de Neo.
#[derive(Debug, Clone, PartialEq)]
pub enum Ev {
    /// L'identifiant du fil du harnais (pour reprendre la conversation au tour suivant).
    Thread(String),
    Text(String),
    Thinking(String),
    ToolStart {
        id: String,
        name: String,
        args: Value,
    },
    ToolEnd {
        id: String,
        name: String,
        output: String,
        error: bool,
    },
    /// Jetons d'une étape (à additionner ; la fin du tour vient du processus).
    Usage(u32, u32),
    /// Fin du tour : `usage` = (jetons d'entrée, jetons de sortie).
    Done {
        usage: Option<(u32, u32)>,
        error: Option<String>,
    },
}

/// La ligne de commande d'un tour : programme, arguments, et ce qu'on écrit sur l'entrée standard.
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub stdin: Option<String>,
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_owned()
}

/// `content` d'un résultat d'outil : un texte, ou une liste de blocs `{type:text,text}`.
fn flat(v: &Value) -> String {
    match v {
        Value::String(t) => t.clone(),
        Value::Array(a) => a
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn launch(
    kind: &str,
    command: &str,
    user_args: &[String],
    model: &str,
    effort: Option<&str>,
    thread: Option<&str>,
    prompt: &str,
) -> Launch {
    let model = (!model.is_empty() && model != "default").then_some(model);
    match kind {
        PROVIDER_KIND_ENGINE_CODEX => {
            let mut a: Vec<String> = ["exec", "--json", "--skip-git-repo-check"]
                .map(String::from)
                .into();
            if let Some(m) = model {
                a.extend(["-m".into(), m.into()]);
            }
            if let Some(e) = effort {
                // Every version of Codex knows the setting; `--effort` is recent.
                a.extend(["-c".into(), format!("model_reasoning_effort={e}")]);
            }
            a.extend(user_args.iter().cloned());
            if let Some(t) = thread {
                a.extend(["resume".into(), t.into()]);
            }
            a.push("-".into());
            Launch {
                program: or(command, "codex"),
                args: a,
                stdin: Some(prompt.to_owned()),
            }
        }
        PROVIDER_KIND_ENGINE_COPILOT => {
            // `-p` runs one prompt and exits; `-s` keeps only the answer. Tool permissions are the user's `args`
            // (`--allow-tool=…`, `--allow-all-tools`): the harness keeps its own rules.
            let mut a: Vec<String> = ["-s"].map(String::from).into();
            if let Some(m) = model {
                a.extend(["--model".into(), m.into()]);
            }
            if let Some(e) = effort {
                a.extend(["--reasoning-effort".into(), e.into()]);
            }
            a.extend(user_args.iter().cloned());
            a.extend(["-p".into(), prompt.into()]);
            Launch {
                program: or(command, "copilot"),
                args: a,
                stdin: None,
            }
        }
        PROVIDER_KIND_ENGINE_OPENCODE => {
            let mut a: Vec<String> = ["run", "--format", "json"].map(String::from).into();
            if let Some(m) = model {
                a.extend(["-m".into(), m.into()]);
            }
            if let Some(e) = effort {
                a.extend(["--variant".into(), e.into()]);
            }
            if let Some(t) = thread {
                a.extend(["--session".into(), t.into()]);
            }
            a.extend(user_args.iter().cloned());
            // `--`: a prompt that starts with `-` is text, never an option.
            a.push("--".into());
            a.push(prompt.into());
            Launch {
                program: or(command, "opencode"),
                args: a,
                stdin: None,
            }
        }
        PROVIDER_KIND_ENGINE_KIMI => {
            let mut a: Vec<String> = ["--print", "--output-format", "stream-json"]
                .map(String::from)
                .into();
            if let Some(m) = model {
                a.extend(["-m".into(), m.into()]);
            }
            a.extend(user_args.iter().cloned());
            a.extend(["-c".into(), prompt.into()]);
            Launch {
                program: or(command, "kimi"),
                args: a,
                stdin: None,
            }
        }
        _ => {
            debug_assert_eq!(kind, PROVIDER_KIND_ENGINE_CLAUDE);
            let mut a: Vec<String> = [
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--include-partial-messages",
            ]
            .map(String::from)
            .into();
            if let Some(m) = model {
                a.extend(["--model".into(), m.into()]);
            }
            if let Some(e) = effort {
                a.extend(["--effort".into(), e.into()]);
            }
            if let Some(t) = thread {
                a.extend(["--resume".into(), t.into()]);
            }
            a.extend(user_args.iter().cloned());
            Launch {
                program: or(command, "claude"),
                args: a,
                stdin: Some(prompt.to_owned()),
            }
        }
    }
}

fn or(v: &str, d: &str) -> String {
    if v.is_empty() { d } else { v }.to_owned()
}

/// Claude Code (`claude -p --output-format stream-json --include-partial-messages`).
/// `streamed`: du texte est déjà arrivé par morceaux pour le message en cours (le message complet qui suit ne le
/// répète pas).
pub fn parse_claude(line: &str, streamed: &mut bool) -> Vec<Ev> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    match v["type"].as_str().unwrap_or("") {
        "system" if v["subtype"] == "init" => {
            let id = s(&v["session_id"]);
            if id.is_empty() {
                vec![]
            } else {
                vec![Ev::Thread(id)]
            }
        }
        "stream_event" => {
            let e = &v["event"];
            match e["type"].as_str().unwrap_or("") {
                "message_start" => {
                    *streamed = false;
                    vec![]
                }
                "content_block_delta" => match e["delta"]["type"].as_str().unwrap_or("") {
                    "text_delta" => {
                        *streamed = true;
                        vec![Ev::Text(s(&e["delta"]["text"]))]
                    }
                    "thinking_delta" => vec![Ev::Thinking(s(&e["delta"]["thinking"]))],
                    _ => vec![],
                },
                _ => vec![],
            }
        }
        "assistant" => {
            let mut out = Vec::new();
            for b in v["message"]["content"].as_array().into_iter().flatten() {
                match b["type"].as_str().unwrap_or("") {
                    "text" if !*streamed => out.push(Ev::Text(s(&b["text"]))),
                    "tool_use" => out.push(Ev::ToolStart {
                        id: s(&b["id"]),
                        name: s(&b["name"]),
                        args: b["input"].clone(),
                    }),
                    _ => {}
                }
            }
            out
        }
        "user" => v["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| b["type"] == "tool_result")
            .map(|b| Ev::ToolEnd {
                id: s(&b["tool_use_id"]),
                name: String::new(),
                output: flat(&b["content"]),
                error: b["is_error"].as_bool().unwrap_or(false),
            })
            .collect(),
        "result" => {
            let u = &v["usage"];
            let n = |k: &str| u[k].as_u64().unwrap_or(0) as u32;
            let prompt =
                n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens");
            let error = (v["is_error"].as_bool().unwrap_or(false)
                || v["subtype"].as_str().is_some_and(|t| t != "success"))
            .then(|| {
                let r = s(&v["result"]);
                if r.is_empty() {
                    "the harness reported an error".to_owned()
                } else {
                    r
                }
            });
            vec![Ev::Done {
                usage: u.is_object().then(|| (prompt, n("output_tokens"))),
                error,
            }]
        }
        _ => vec![],
    }
}

/// Codex (`codex exec --json`).
pub fn parse_codex(line: &str) -> Vec<Ev> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    match v["type"].as_str().unwrap_or("") {
        "thread.started" => vec![Ev::Thread(s(&v["thread_id"]))],
        "turn.completed" => {
            let u = &v["usage"];
            let n = |k: &str| u[k].as_u64().unwrap_or(0) as u32;
            vec![Ev::Done {
                usage: u
                    .is_object()
                    .then(|| (n("input_tokens"), n("output_tokens"))),
                error: None,
            }]
        }
        "turn.failed" | "error" => {
            let m = s(&v["error"]["message"]);
            let m = if m.is_empty() { s(&v["message"]) } else { m };
            vec![Ev::Done {
                usage: None,
                error: Some(if m.is_empty() {
                    "the harness reported an error".into()
                } else {
                    m
                }),
            }]
        }
        t @ ("item.started" | "item.completed") => {
            let it = &v["item"];
            let id = s(&it["id"]);
            let done = t == "item.completed";
            let (name, args, output, error) = match it["type"].as_str().unwrap_or("") {
                "agent_message" => {
                    return if done {
                        vec![Ev::Text(s(&it["text"]))]
                    } else {
                        vec![]
                    };
                }
                "reasoning" => {
                    return if done {
                        vec![Ev::Thinking(s(&it["text"]))]
                    } else {
                        vec![]
                    };
                }
                "command_execution" => (
                    "shell".to_owned(),
                    json!({"command": s(&it["command"])}),
                    s(&it["aggregated_output"]),
                    it["exit_code"].as_i64().is_some_and(|c| c != 0),
                ),
                "file_change" => (
                    "apply_patch".to_owned(),
                    json!({"changes": it["changes"]}),
                    String::new(),
                    it["status"] == "failed",
                ),
                "mcp_tool_call" => (
                    format!("{}.{}", s(&it["server"]), s(&it["tool"])),
                    it["arguments"].clone(),
                    flat(&it["result"]["content"]),
                    it["status"] == "failed",
                ),
                "web_search" => (
                    "web_search".to_owned(),
                    json!({"query": s(&it["query"])}),
                    String::new(),
                    false,
                ),
                _ => return vec![],
            };
            let mut out = Vec::new();
            if !done {
                out.push(Ev::ToolStart { id, name, args });
            } else {
                out.push(Ev::ToolEnd {
                    id,
                    name,
                    output,
                    error,
                });
            }
            out
        }
        _ => vec![],
    }
}

/// GitHub Copilot (`copilot -s -p …`) : du texte seul, une ligne à la fois (pas d'événements d'outils).
pub fn parse_copilot(line: &str) -> Vec<Ev> {
    vec![Ev::Text(format!("{line}\n"))]
}

/// OpenCode (`opencode run --format json`) : un objet par ligne, `type` = `text`, `tool_use`, `step_finish`…
/// Le schéma n'est pas documenté officiellement : on lit ce qu'on reconnaît (`part.text`, `part.tool`, `part.state`,
/// `part.tokens`, `sessionID`) et une ligne qui n'est pas du JSON est du texte.
pub fn parse_opencode(line: &str) -> Vec<Ev> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![Ev::Text(format!("{line}\n"))];
    };
    let mut out = Vec::new();
    if let Some(id) = v["sessionID"].as_str().filter(|t| !t.is_empty()) {
        out.push(Ev::Thread(id.to_owned()));
    }
    let part = if v["part"].is_object() {
        &v["part"]
    } else {
        &v
    };
    match v["type"].as_str().unwrap_or("") {
        "text" => {
            let t = s(&part["text"]);
            if !t.is_empty() {
                out.push(Ev::Text(t));
            }
        }
        "tool_use" => {
            let id = if part["callID"].is_string() {
                s(&part["callID"])
            } else {
                s(&part["id"])
            };
            let name = s(&part["tool"]);
            out.push(Ev::ToolStart {
                id: id.clone(),
                name: name.clone(),
                args: part["state"]["input"].clone(),
            });
            let status = part["state"]["status"].as_str().unwrap_or("");
            if matches!(status, "completed" | "error") {
                out.push(Ev::ToolEnd {
                    id,
                    name,
                    output: flat(&part["state"]["output"]),
                    error: status == "error",
                });
            }
        }
        "step_finish" => {
            let n = |k: &str| part["tokens"][k].as_u64().unwrap_or(0) as u32;
            let (i, o) = (n("input"), n("output"));
            if i + o > 0 {
                out.push(Ev::Usage(i, o));
            }
        }
        "error" => out.push(Ev::Done {
            usage: None,
            error: Some("the harness reported an error".into()),
        }),
        _ => {}
    }
    out
}

/// Kimi (`kimi --print --output-format stream-json`) : des messages au format OpenAI, une ligne chacun.
pub fn parse_kimi(line: &str) -> Vec<Ev> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    match v["role"].as_str().unwrap_or("") {
        "assistant" => {
            let mut out = Vec::new();
            let text = flat(&v["content"]);
            if !text.is_empty() {
                out.push(Ev::Text(text));
            }
            for c in v["tool_calls"].as_array().into_iter().flatten() {
                let args = c["function"]["arguments"]
                    .as_str()
                    .and_then(|a| serde_json::from_str::<Value>(a).ok())
                    .unwrap_or(Value::Null);
                out.push(Ev::ToolStart {
                    id: s(&c["id"]),
                    name: s(&c["function"]["name"]),
                    args,
                });
            }
            out
        }
        "tool" => vec![Ev::ToolEnd {
            id: s(&v["tool_call_id"]),
            name: String::new(),
            output: flat(&v["content"]),
            error: false,
        }],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_streams_text_once_and_reports_tools_and_usage() {
        let mut streamed = false;
        let mut all = Vec::new();
        for l in [
            r#"{"type":"system","subtype":"init","session_id":"abc"}"#,
            r#"{"type":"stream_event","event":{"type":"message_start"}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hel"}}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hello"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"a.txt"}],"is_error":false}]}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"Hello","usage":{"input_tokens":3,"cache_read_input_tokens":7,"output_tokens":2}}"#,
        ] {
            all.extend(parse_claude(l, &mut streamed));
        }
        assert_eq!(all[0], Ev::Thread("abc".into()));
        assert_eq!(all[1], Ev::Text("Hel".into()));
        // The full message does not repeat the streamed text, but its tool call counts.
        assert!(matches!(&all[2], Ev::ToolStart { id, name, .. } if id == "t1" && name == "Bash"));
        assert_eq!(
            all[3],
            Ev::ToolEnd {
                id: "t1".into(),
                name: String::new(),
                output: "a.txt".into(),
                error: false
            }
        );
        assert_eq!(
            all[4],
            Ev::Done {
                usage: Some((10, 2)),
                error: None
            }
        );
    }

    #[test]
    fn claude_error_result_carries_its_message() {
        let mut st = false;
        let e = parse_claude(
            r#"{"type":"result","subtype":"error_max_turns","is_error":true,"result":"too many turns"}"#,
            &mut st,
        );
        assert!(matches!(&e[0], Ev::Done { error: Some(m), .. } if m == "too many turns"));
    }

    #[test]
    fn codex_items_become_text_and_tool_calls() {
        let evs: Vec<Ev> = [
            r#"{"type":"thread.started","thread_id":"th1"}"#,
            r#"{"type":"item.started","item":{"id":"i1","type":"command_execution","command":"ls"}}"#,
            r#"{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"ls","aggregated_output":"x\n","exit_code":1}}"#,
            r#"{"type":"item.completed","item":{"id":"i2","type":"agent_message","text":"done"}}"#,
            r#"{"type":"turn.completed","usage":{"input_tokens":5,"output_tokens":6}}"#,
        ]
        .iter()
        .flat_map(|l| parse_codex(l))
        .collect();
        assert_eq!(evs[0], Ev::Thread("th1".into()));
        assert!(matches!(&evs[1], Ev::ToolStart { name, .. } if name == "shell"));
        assert!(matches!(&evs[2], Ev::ToolEnd { error: true, output, .. } if output == "x\n"));
        assert_eq!(evs[3], Ev::Text("done".into()));
        assert_eq!(
            evs[4],
            Ev::Done {
                usage: Some((5, 6)),
                error: None
            }
        );
    }

    #[test]
    fn kimi_messages_are_read_in_the_openai_shape() {
        let a = parse_kimi(
            r#"{"role":"assistant","content":"hi","tool_calls":[{"id":"c1","function":{"name":"sh","arguments":"{\"x\":1}"}}]}"#,
        );
        assert_eq!(a[0], Ev::Text("hi".into()));
        assert!(matches!(&a[1], Ev::ToolStart { id, args, .. } if id == "c1" && args["x"] == 1));
    }

    #[test]
    fn the_command_line_follows_the_kind() {
        let l = launch(
            PROVIDER_KIND_ENGINE_CLAUDE,
            "",
            &["--permission-mode".into(), "acceptEdits".into()],
            "sonnet",
            Some("max"),
            Some("t"),
            "hi",
        );
        assert_eq!(l.program, "claude");
        assert!(l.args.windows(2).any(|w| w == ["--resume", "t"]));
        assert!(l.args.windows(2).any(|w| w == ["--model", "sonnet"]));
        assert!(l.args.windows(2).any(|w| w == ["--effort", "max"]));
        assert_eq!(l.stdin.as_deref(), Some("hi"));
        let c = launch(
            PROVIDER_KIND_ENGINE_CODEX,
            "/opt/codex",
            &[],
            "default",
            None,
            None,
            "p",
        );
        assert_eq!(
            (c.program.as_str(), c.args.last().map(String::as_str)),
            ("/opt/codex", Some("-"))
        );
        assert!(!c.args.contains(&"-m".to_owned()));
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;

    #[test]
    fn opencode_events_are_read_and_plain_lines_are_text() {
        let t = parse_opencode(r#"{"type":"text","sessionID":"ses_1","part":{"text":"Salut"}}"#);
        assert!(matches!(&t[0], Ev::Thread(id) if id == "ses_1"));
        assert!(matches!(&t[1], Ev::Text(x) if x == "Salut"));
        let u = parse_opencode(
            r#"{"type":"tool_use","part":{"callID":"c1","tool":"bash","state":{"status":"completed","input":{"command":"ls"},"output":"a.txt"}}}"#,
        );
        assert!(matches!(&u[0], Ev::ToolStart { name, .. } if name == "bash"));
        assert!(matches!(&u[1], Ev::ToolEnd { output, error: false, .. } if output == "a.txt"));
        let f =
            parse_opencode(r#"{"type":"step_finish","part":{"tokens":{"input":10,"output":4}}}"#);
        assert!(matches!(&f[0], Ev::Usage(10, 4)));
        assert!(matches!(&parse_opencode("progress…")[0], Ev::Text(_)));
        assert!(matches!(&parse_copilot("hello")[0], Ev::Text(x) if x == "hello\n"));
    }

    #[test]
    fn copilot_and_opencode_command_lines() {
        let c = launch(
            PROVIDER_KIND_ENGINE_COPILOT,
            "",
            &["--allow-all-tools".into()],
            "gpt-5",
            None,
            None,
            "hi",
        );
        assert_eq!(c.program, "copilot");
        assert_eq!(
            c.args,
            ["-s", "--model", "gpt-5", "--allow-all-tools", "-p", "hi"]
        );
        let o = launch(
            PROVIDER_KIND_ENGINE_OPENCODE,
            "",
            &[],
            "",
            None,
            Some("ses_1"),
            "hi",
        );
        assert_eq!(
            o.args,
            ["run", "--format", "json", "--session", "ses_1", "--", "hi"]
        );
    }
}
