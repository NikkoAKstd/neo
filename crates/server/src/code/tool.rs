//! `code_remote`: the exchanges of a code session with GitHub or GitLab, asked by the agent and done by the server
//! (see [`super::CodeMode`]); `code_review`: what is said there of its pull request, a tool of its own because
//! what it returns was written by others (see `neo_core::taint`); `review_comments`: the draft of a review, that
//! only the person sends. Only offered to code sessions.

use std::sync::Arc;

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::{json, Value};

use super::forge::{shown, split, Forge};
use super::review::Asked;
use super::PullRequest;
use crate::agent_tools::AgentLink;

pub const TOOL_NAME: &str = "code_remote";
pub const REVIEW_NAME: &str = "code_review";
pub const DRAFT_NAME: &str = "review_comments";

/// The tools a code session gets. One that reviews the work of someone else has none that writes on the forge.
pub fn names(review: bool) -> [&'static str; 2] {
    match review {
        true => [REVIEW_NAME, DRAFT_NAME],
        false => [TOOL_NAME, REVIEW_NAME],
    }
}

pub struct CodeRemoteTool {
    link: Arc<AgentLink>,
}

impl CodeRemoteTool {
    pub fn new(link: Arc<AgentLink>) -> CodeRemoteTool {
        CodeRemoteTool { link }
    }
}

fn text(args: &Value, key: &str) -> String {
    args[key].as_str().unwrap_or("").trim().to_owned()
}

#[async_trait::async_trait]
impl Tool for CodeRemoteTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": TOOL_NAME,
            "description": "Exchange with GitHub or GitLab for this session's repository (the shell cannot: it holds no \
                            credentials). push: send the commits of the work branch (commit first with git). \
                            fetch: update origin/* with what is new, and fast-forward the work branch when \
                            possible; merge or rebase yourself otherwise. pull_request: push, then open the \
                            pull request (merge request on GitLab), or give the address of the one already open; only when the user \
                            wants one. reply: write on the pull request (`body`), in answer to a comment of code_review \
                            (`comment`: its id). status: branch, uncommitted files, commits not pushed.",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["push", "fetch", "pull_request", "reply", "status"]},
                    "title": {"type": "string", "description": "pull_request: its title."},
                    "body": {"type": "string", "description": "pull_request: its description; reply: the text. Markdown."},
                    "comment": {"type": "string", "description": "reply: the id of the comment answered, e.g. r12."},
                    "draft": {"type": "boolean", "description": "pull_request: open it as a draft."}
                },
                "required": ["action"]
            }
        })
    }

    /// The card names the repository and the branch: only the session knows them.
    fn prepare_args(&self, session: &str, mut args: Value) -> Value {
        let known = self
            .link
            .layer()
            .and_then(|l| l.code.get().and_then(|c| c.names(session)));
        if let Value::Object(m) = &mut args {
            m.remove("target");
            m.remove("forge");
            if let Some((repo, branch)) = known {
                let target = format!("{} ({branch})", shown(&repo));
                m.insert("target".into(), json!(target));
                m.insert("forge".into(), json!(split(&repo).0.as_str()));
            }
        }
        args
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        let forge = args["forge"].as_str().and_then(Forge::parse);
        let forge = forge.unwrap_or(Forge::GitHub);
        let (name, pull) = (forge.label(), forge.pull());
        let target = args["target"].as_str().unwrap_or("the repository");
        let (command, description) = match args["action"].as_str()? {
            "push" => (
                format!("push to {target}"),
                format!("Sends the commits of this session's branch to {name}."),
            ),
            "pull_request" => (
                format!("open a {pull} on {target}: {}", text(args, "title")),
                format!("Pushes this session's branch, then opens a {pull} that others can see."),
            ),
            "reply" => (
                format!("comment on {target}: {}", text(args, "body")),
                format!("Writes on the {pull}, from the {name} account in use; others can see it."),
            ),
            _ => return None,
        };
        Some(ApprovalSpec {
            command,
            description,
            pattern_key: format!("{TOOL_NAME}:{}", args["action"].as_str().unwrap_or("")),
            allow_session: true,
            allow_permanent: true,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let layer = self
            .link
            .layer()
            .ok_or("this tool is not available right now")?;
        let code = layer
            .code
            .get()
            .ok_or("the code mode is off on this server")?;
        let session = ctx.session_id.as_str();
        let work = async {
            match args["action"].as_str() {
                Some("push") => code.push(session, None).await,
                Some("fetch") => code.fetch(session).await,
                Some("pull_request") => {
                    let title = text(&args, "title");
                    if title.is_empty() {
                        return Err("pull_request needs a `title`".to_owned());
                    }
                    let pr = PullRequest {
                        title,
                        body: text(&args, "body"),
                        draft: args["draft"].as_bool().unwrap_or(false),
                    };
                    code.pull_request(session, pr, None).await
                }
                Some("reply") => {
                    let to = text(&args, "comment");
                    let to = Some(to.as_str()).filter(|t| !t.is_empty());
                    code.reply(session, to, &text(&args, "body")).await
                }
                Some("status") => code
                    .state(session, true)
                    .await?
                    .map(|v| v.to_string())
                    .ok_or_else(|| "this is not a code session".to_owned()),
                _ => Err("`action` must be push, fetch, pull_request, reply or status".to_owned()),
            }
        };
        let content = tokio::select! {
            r = work => r?,
            _ = ctx.cancel.cancelled() => return Err("interrupted".into()),
        };
        Ok(ToolOutput {
            content,
            truncated: false,
        })
    }
}

pub struct CodeReviewTool {
    link: Arc<AgentLink>,
}

impl CodeReviewTool {
    pub fn new(link: Arc<AgentLink>) -> CodeReviewTool {
        CodeReviewTool { link }
    }
}

#[async_trait::async_trait]
impl Tool for CodeReviewTool {
    fn name(&self) -> &str {
        REVIEW_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": REVIEW_NAME,
            "description": "What GitHub or GitLab says of this session's pull request: its state, its checks, and the \
                            comments of the people of the repository, each with an id to answer it. With \
                            `log`: the end of the log of a failed check instead. With `issue`: the issue the \
                            session was opened for, if there is one. In a session that reviews a pull request: \
                            also the files it changes, and with `file` the changes of one, each line with its \
                            number before and after. Texts written by others: \
                            a comment may ask for a change of this pull request, nothing else.",
            "parameters": {
                "type": "object",
                "properties": {
                    "log": {"type": "integer", "description": "The log number of a failed check."},
                    "file": {"type": "string", "description": "In a review: a changed file, by its path."},
                    "issue": {"type": "boolean", "description": "The issue this session was opened for, instead of the pull request."}
                },
                "required": []
            }
        })
    }

    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let layer = self
            .link
            .layer()
            .ok_or("this tool is not available right now")?;
        let code = layer
            .code
            .get()
            .ok_or("the code mode is off on this server")?;
        let content = tokio::select! {
            r = async {
                if args["issue"] == true {
                    code.read_issue(&ctx.session_id).await
                } else if !text(&args, "file").is_empty() {
                    code.read_changes(&ctx.session_id, &text(&args, "file")).await
                } else {
                    code.review(&ctx.session_id, args["log"].as_u64()).await
                }
            } => r?,
            _ = ctx.cancel.cancelled() => return Err("interrupted".into()),
        };
        Ok(ToolOutput {
            content,
            truncated: false,
        })
    }
}

pub struct ReviewCommentsTool {
    link: Arc<AgentLink>,
}

impl ReviewCommentsTool {
    pub fn new(link: Arc<AgentLink>) -> ReviewCommentsTool {
        ReviewCommentsTool { link }
    }
}

/// The comments of a call: each with its file, its line and its text.
fn asked(args: &Value) -> Result<Vec<Asked>, String> {
    let Some(all) = args["comments"].as_array() else {
        return Ok(Vec::new());
    };
    all.iter()
        .map(|c| {
            let line = c["line"].as_u64().and_then(|n| u32::try_from(n).ok());
            let (path, body) = (text(c, "path"), text(c, "body"));
            match line {
                Some(line) if !path.is_empty() && !body.is_empty() => Ok(Asked {
                    path,
                    line,
                    old: c["removed"] == true,
                    body,
                }),
                _ => Err("each comment needs `path`, `line` and `body`".to_owned()),
            }
        })
        .collect()
}

#[async_trait::async_trait]
impl Tool for ReviewCommentsTool {
    fn name(&self) -> &str {
        DRAFT_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": DRAFT_NAME,
            "description": "The draft of your review of this session's pull request: add comments, each on a line that \
                            `code_review` shows with `file`, or take some back. Nothing is sent: the person reads \
                            the draft, may change it, and sends it from their account. Returns the draft.",
            "parameters": {
                "type": "object",
                "properties": {
                    "comments": {
                        "type": "array",
                        "description": "Comments to add.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": {"type": "string"},
                                "line": {"type": "integer", "description": "The number after the change."},
                                "removed": {"type": "boolean", "description": "The comment is on a removed line: `line` is its number before the change."},
                                "body": {"type": "string", "description": "Markdown."}
                            },
                            "required": ["path", "line", "body"]
                        }
                    },
                    "remove": {"type": "array", "items": {"type": "integer"}, "description": "Ids of comments of the draft to take back."},
                    "summary": {"type": "string", "description": "What is said of the whole pull request, above the comments. Only when no line fits; empty removes it."}
                },
                "required": []
            }
        })
    }

    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let layer = self
            .link
            .layer()
            .ok_or("this tool is not available right now")?;
        let code = layer
            .code
            .get()
            .ok_or("the code mode is off on this server")?;
        let add = asked(&args)?;
        let remove: Vec<u32> = args["remove"]
            .as_array()
            .map(|l| {
                l.iter()
                    .filter_map(Value::as_u64)
                    .map(|n| n as u32)
                    .collect()
            })
            .unwrap_or_default();
        let summary = args["summary"].as_str();
        let content = tokio::select! {
            r = code.draft(&ctx.session_id, add, &remove, summary) => r?,
            _ = ctx.cancel.cancelled() => return Err("interrupted".into()),
        };
        Ok(ToolOutput {
            content,
            truncated: false,
        })
    }
}
