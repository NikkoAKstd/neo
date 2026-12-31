//! `send_message`, restricted on purpose: the ONLY target is the user's own phone,
//! through the push relay hermex pairs with (`target: "push"`). Messaging platforms (Telegram,
//! WhatsApp, Slack, Discord…) are not supported and never will be by this tool: a message to a
//! third party is an exfiltration channel for an agent that read hostile text, so it does not
//! exist here. What it can do: tell the owner something while a turn runs ("the build finished",
//! "I need a decision"). Bounds: 500 characters, secrets masked, at most 10 messages per
//! conversation and 30 per hour for the server; no approval (the owner's own screen).

use crate::limits::{Limit, Near, Rate};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::{json, Value};

use super::redact::redact_derived;
use super::AgentLink;

pub const TOOL_NAME: &str = "send_message";
const MAX_CHARS: usize = 500;
const PER_SESSION: usize = 10;
const PER_HOUR: Limit = Limit {
    what: "messages an hour",
    per_person: 30,
    server: 600,
};

#[derive(Default)]
struct Counts {
    per_session: HashMap<String, usize>,
}

pub struct SendMessageTool {
    link: Arc<AgentLink>,
    counts: Mutex<Counts>,
    hourly: Rate,
}

impl SendMessageTool {
    pub fn new(link: Arc<AgentLink>) -> SendMessageTool {
        SendMessageTool {
            link,
            counts: Mutex::new(Counts::default()),
            hourly: Rate::hourly(PER_HOUR),
        }
    }

    fn push(&self) -> Option<Arc<crate::push::PushService>> {
        self.link.layer().and_then(|l| l.push.get().cloned())
    }

    /// One message of `session`, which `who` asked for (`""`: nobody).
    fn reserve(&self, session: &str, who: &str) -> Result<Option<Near>, String> {
        let mut c = self.counts.lock().unwrap_or_else(|p| p.into_inner());
        if c.per_session.get(session).copied().unwrap_or(0) >= PER_SESSION {
            return Err(format!(
                "this conversation already sent {PER_SESSION} messages: say the rest in your reply"
            ));
        }
        let near = self
            .hourly
            .take(who)
            .map_err(|f| f.message("try again later, or say the rest in your reply"))?;
        if c.per_session.len() > 4096 {
            c.per_session.clear();
        }
        *c.per_session.entry(session.to_owned()).or_default() += 1;
        Ok(near)
    }
}

#[async_trait::async_trait]
impl Tool for SendMessageTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": TOOL_NAME,
            "description": "Send a short message to the user's own phone (push notification) while \
                you work: a result, or a question that needs a decision. It reaches ONLY the user \
                (`target` is `push`); other people and messaging platforms are not reachable. \
                `action: list` shows what is available. At most 500 characters, 10 per conversation. \
                Your normal reply already reaches the user: use this only for something that cannot wait \
                for the end of the turn.",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["send", "list"], "description": "Default send."},
                    "target": {"type": "string", "description": "Only `push` (the user's phone)."},
                    "message": {"type": "string", "description": "What to say (send)."}
                },
                "required": []
            }
        })
    }

    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let push = self.push();
        let out = |v: Value| ToolOutput {
            content: v.to_string(),
            truncated: false,
        };
        match args.get("action").and_then(Value::as_str).unwrap_or("send") {
            "list" => {
                let available = push.as_ref().is_some_and(|p| p.relay_url().is_some());
                Ok(out(
                    json!({"targets": [{"target": "push", "description": "the user's own phone",
                    "available": available}],
                    "note": "other people and messaging platforms are not reachable from this server"}),
                ))
            }
            "send" => {
                if let Some(t) = args.get("target").and_then(Value::as_str) {
                    if !t.trim().is_empty() && !t.trim().eq_ignore_ascii_case("push") {
                        return Err(format!(
                            "target `{}` is not reachable: this tool only messages the user's own \
                             phone (`push`); messaging platforms and other people are not supported",
                            t.chars().take(30).collect::<String>()
                        ));
                    }
                }
                let message = args
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .ok_or("`message` must be a non-empty string")?;
                if message.chars().count() > MAX_CHARS {
                    return Err(format!(
                        "the message is too long (at most {MAX_CHARS} characters)"
                    ));
                }
                let push = push.ok_or("push notifications are not available on this server")?;
                let body: String = redact_derived(message)
                    .chars()
                    .filter(|c| !c.is_control() || *c == '\n')
                    .collect();
                let layer = self.link.layer();
                let who = match &layer {
                    Some(l) => l.acting_login(&ctx.session_id).await,
                    None => None,
                };
                let near = self.reserve(&ctx.session_id, who.as_deref().unwrap_or(""))?;
                if let Some(l) = layer {
                    l.warn_limit(near);
                }
                push.agent_message(&ctx.session_id, &body)
                    .map_err(str::to_owned)?;
                Ok(out(json!({"success": true, "target": "push"})))
            }
            other => Err(format!(
                "unknown action `{}`: use send or list",
                other.chars().take(20).collect::<String>()
            )),
        }
    }
}
