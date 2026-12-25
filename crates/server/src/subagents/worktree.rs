//! Git worktrees of subagents (`delegation.worktrees`, `delegate_task` `worktree: true`).
//!
//! Git runs in the TOOL DAEMON, through its `shell_exec` (the same confinement as any command: no
//! privileges, no network unless `tools.network` gives it, the session's folders only): the server
//! never touches a repository. Per child: a branch `neo/<child id>` and the folder
//! `.neo-worktrees/<child id>` at the top of the repository the parent session works in (added to
//! `.git/info/exclude`). Nothing is pushed. At the end: a worktree without a new commit and without
//! a change is removed with its branch; any other is kept and its branch and folder are named in the
//! child's result.
//!
//! What this does NOT do: the child's tools are the parent's, so the child is TOLD (in its prompt)
//! the folder to put in front of its paths; it is not enforced by a separate root.

use std::sync::Arc;

use neo_tools::client::ToolClient;
use neo_tools::wire::Limits;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::registry::{WorktreeInfo, Worktrees};

const TIMEOUT_S: u64 = 60;
const MAX_OUTPUT: usize = 8 * 1024;

pub struct GitWorktrees {
    client: Arc<ToolClient>,
}

impl GitWorktrees {
    pub fn new(client: Arc<ToolClient>) -> GitWorktrees {
        GitWorktrees { client }
    }

    /// Runs a script in the working folder of `session`; `(ok, output)`.
    async fn sh(&self, session: &str, script: &str) -> Result<(bool, String), String> {
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let out = self
            .client
            .exec_with_cancel(
                session,
                &format!("wt-{}", script.len()),
                "shell_exec",
                json!({"command": script, "timeout_s": TIMEOUT_S}),
                Limits {
                    timeout_s: TIMEOUT_S + 2,
                    max_output: MAX_OUTPUT,
                },
                tx,
                &CancellationToken::new(),
            )
            .await;
        // A non-zero exit is `ToolError::Failed(text)`, the text holding the output.
        match out {
            Ok(o) => Ok((true, o.content)),
            Err(neo_tools::client::ToolError::Failed(text)) => Ok((false, text)),
            Err(_) => Err("the tool daemon did not answer".to_owned()),
        }
    }
}

/// A child id (`sa-<n>-<hex>`) is safe to put in a command; anything else is refused.
fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A relative path made of plain names: what the daemon printed, checked before it is reused.
fn safe_rel(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 300
        && !p.starts_with('/')
        && p.split('/').all(|c| {
            !c.is_empty()
                && c != "."
                && c != ".."
                && c.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+'))
        })
}

#[async_trait::async_trait]
impl Worktrees for GitWorktrees {
    async fn create(&self, parent: &str, child: &str) -> Result<WorktreeInfo, String> {
        if !safe_id(child) {
            return Err("unusable child id".into());
        }
        let script = format!(
            "top=$(git rev-parse --show-toplevel 2>/dev/null) || {{ echo NOT_A_REPO; exit 3; }}\n\
             base=$(git rev-parse HEAD 2>/dev/null) || {{ echo NO_COMMIT; exit 4; }}\n\
             mkdir -p \"$top/.neo-worktrees\" || exit 5\n\
             ex=\"$top/.git/info/exclude\"\n\
             grep -qs '^/.neo-worktrees/$' \"$ex\" || echo '/.neo-worktrees/' >> \"$ex\" 2>/dev/null\n\
             git worktree add -q -b neo/{child} \"$top/.neo-worktrees/{child}\" HEAD || exit 6\n\
             rel=$(cd \"$top/.neo-worktrees/{child}\" && realpath --relative-to=\"$OLDPWD\" . 2>/dev/null)\n\
             echo \"WT:${{rel:-.neo-worktrees/{child}}}\"\n\
             echo \"BASE:$base\"\n"
        );
        let (ok, out) = self.sh(parent, &script).await?;
        if !ok {
            let why = if out.contains("NOT_A_REPO") {
                "the working folder of the session is not inside a git repository"
            } else if out.contains("NO_COMMIT") {
                "the repository has no commit yet"
            } else {
                "git could not make the worktree (is git installed for the tool daemon?)"
            };
            return Err(why.to_owned());
        }
        let line = |k: &str| {
            out.lines()
                .find_map(|l| l.strip_prefix(k))
                .map(str::trim)
                .map(str::to_owned)
        };
        let path = line("WT:")
            .filter(|p| safe_rel(p))
            .ok_or("git printed an unusable path")?;
        let base = line("BASE:")
            .filter(|b| b.len() >= 7 && b.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or("git printed an unusable commit")?;
        Ok(WorktreeInfo {
            path,
            branch: format!("neo/{child}"),
            base,
        })
    }

    async fn finish(&self, parent: &str, wt: &WorktreeInfo) -> String {
        if !safe_rel(&wt.path) || !wt.base.bytes().all(|c| c.is_ascii_hexdigit()) {
            return String::new();
        }
        let script = format!(
            "abs=$(cd '{p}' 2>/dev/null && pwd -P) || {{ echo GONE; exit 0; }}\n\
             dirty=$(git -C \"$abs\" status --porcelain 2>/dev/null | wc -l | tr -d ' ')\n\
             ahead=$(git -C \"$abs\" rev-list --count {b}..HEAD 2>/dev/null || echo 0)\n\
             if [ \"$dirty\" -eq 0 ] && [ \"$ahead\" -eq 0 ]; then\n\
               git worktree remove --force \"$abs\" >/dev/null 2>&1\n\
               git branch -D '{br}' >/dev/null 2>&1\n\
               echo CLEAN\n\
             else echo \"KEPT dirty=$dirty ahead=$ahead\"; fi\n",
            p = wt.path,
            b = wt.base,
            br = wt.branch
        );
        match self.sh(parent, &script).await {
            Ok((true, out)) if out.contains("CLEAN") => "Worktree: no change, removed.".to_owned(),
            Ok((true, out)) if out.contains("KEPT") => {
                let n = |k: &str| {
                    out.split_whitespace()
                        .find_map(|w| w.strip_prefix(k))
                        .unwrap_or("?")
                        .to_owned()
                };
                format!(
                    "Worktree kept: branch `{}` in the folder `{}` ({} uncommitted file(s), {} commit(s) beyond `{}`). Nothing was pushed; merge or remove it yourself (`git worktree remove`).",
                    wt.branch,
                    wt.path,
                    n("dirty="),
                    n("ahead="),
                    &wt.base[..7.min(wt.base.len())]
                )
            }
            _ => format!(
                "Worktree: its state could not be read; branch `{}`, folder `{}` may remain.",
                wt.branch, wt.path
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_paths_are_checked_before_they_reach_a_command() {
        assert!(safe_id("sa-0-ab12cd34"));
        for bad in ["", "a b", "a;b", "$(x)", "../x"] {
            assert!(!safe_id(bad), "{bad}");
        }
        assert!(safe_rel(".neo-worktrees/sa-0-ab12"));
        for bad in ["/abs", "a/../b", "a b", "a;b", "", "a//b"] {
            assert!(!safe_rel(bad), "{bad}");
        }
    }
}
