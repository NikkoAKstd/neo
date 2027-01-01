//! The clone, on the tool daemon's side: made from the files the server sends, read (state, diff) and
//! turned into a bundle to push. Only local git here, without network and without any credential.

use std::path::Path;
use std::time::Duration;

use neo_core::netpolicy::{NetMode, NetSettings};
use neo_tools::bytes_client::{read_chunk, write_all, BytesError};
use neo_tools::client::{ToolClient, ToolError};
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::git::{Scratch, UNPACK};
use crate::rest::git::{quote, script, split_footer};

const LOCAL_TIMEOUT: Duration = Duration::from_secs(120);
const OUTPUT_MAX: usize = 60 * 1024;
/// Largest bundle one push may send.
const BUNDLE_MAX: u64 = 512 * 1024 * 1024;
const FILES_SHOWN: usize = 300;

/// Where the files and bundles pass, inside the clone; never kept, never committed.
const EXCHANGE: &str = ".neo-exchange";

/// What the tools and programs leave in a folder, kept out of the commits of the session.
const EXCLUDE: &str = "/.neo*\n/.cache/\n/.npm/\n/.local/\n/.config/\n";

/// The tool daemon refuses to cut a command off from the network ([`plainly`]).
pub const NO_ISOLATION: &str =
    "the tool service may not cut neo's own git off from the network (its unit or the kernel refuses): on the \
     server, run sudo ./install.sh update --tools-namespaces allow";
pub const NO_GIT: &str = "git is not installed where the tools run";

/// What a local git command said, where the refusal of the daemon becomes what to do about it.
pub(crate) fn plainly(said: &str) -> String {
    if said.contains(neo_tools::client::ISOLATION_REFUSED) {
        return NO_ISOLATION.into();
    }
    said.to_owned()
}

pub struct Workspace<'a> {
    pub client: &'a ToolClient,
    pub session: &'a str,
}

/// How the clone stands compared with the remote and with where it started.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Changes {
    /// The branch checked out right now (empty: none).
    pub branch: String,
    /// Changed files not committed.
    pub uncommitted: usize,
    /// Commits of the work branch the remote does not have.
    pub unpushed: usize,
    /// `(path, added, removed)` since the base branch, uncommitted work included.
    pub files: Vec<(String, u64, u64)>,
    pub more_files: bool,
}

impl Changes {
    pub fn all_pushed(&self) -> bool {
        self.uncommitted == 0 && self.unpushed == 0
    }

    pub fn json(&self) -> Value {
        let sum = |f: fn(&(String, u64, u64)) -> u64| self.files.iter().map(f).sum::<u64>();
        json!({
            "current_branch": self.branch,
            "uncommitted": self.uncommitted,
            "unpushed": self.unpushed,
            "added": sum(|f| f.1),
            "removed": sum(|f| f.2),
            "files": self.files.iter().map(|(p, a, r)| json!({"path": p, "added": a, "removed": r})).collect::<Vec<_>>(),
            "more_files": self.more_files,
        })
    }
}

/// `mb`: the commit the work started from; the index `.git/neo-index` holds the whole tree as it is
/// now, new files included, without touching the agent's own index.
fn since_base(base: &str) -> String {
    format!(
        "mb=$(g merge-base HEAD refs/remotes/origin/{b} 2>/dev/null) || mb=$(g rev-parse refs/remotes/origin/{b})\n\
         export GIT_INDEX_FILE=.git/neo-index\n\
         g read-tree HEAD && g add -A\n",
        b = quote(base)
    )
}

impl Workspace<'_> {
    async fn call(&self, args: Value, timeout: Duration) -> Result<(bool, String), String> {
        let (tx, _rx) = mpsc::channel(1);
        let limits = Limits {
            timeout_s: timeout.as_secs() + 2,
            max_output: OUTPUT_MAX,
        };
        let id = format!("code-{}", crate::subagents::random_hex(6));
        match self
            .client
            .exec(self.session, &id, "shell_exec", args, limits, tx)
            .await
        {
            Ok(o) => {
                let (text, code) = split_footer(&o.content);
                Ok((code.is_none_or(|c| c == 0), text.trim_end().to_owned()))
            }
            Err(ToolError::Failed(m)) => Ok((false, split_footer(&m).0.trim_end().to_owned())),
            Err(e) => Err(format!("the tool daemon is not available: {e}")),
        }
    }

    /// Local git commands; `Err` is what they said.
    async fn sh(&self, body: &str) -> Result<String, String> {
        let mut args = json!({
            "command": script(&format!("set -e\n{body}")),
            "timeout_s": LOCAL_TIMEOUT.as_secs(),
        });
        neo_tools::proxy::net_arg(
            &mut args,
            &NetSettings {
                mode: NetMode::Deny,
                allow: Vec::new(),
                ..Default::default()
            },
        );
        let (ok, text) = self.call(args, LOCAL_TIMEOUT).await?;
        if ok {
            return Ok(text);
        }
        let last: Vec<&str> = text.lines().rev().take(4).collect();
        let last: Vec<&str> = last.into_iter().rev().collect();
        Err(match last.join("; ").trim() {
            "" => "a git command failed in the working folder".into(),
            m => plainly(m),
        })
    }

    /// Can this folder be worked in? Asked before anything is downloaded.
    pub async fn check(&self) -> Result<(), String> {
        self.sh(&format!(
            "command -v git >/dev/null || {{ echo {}; exit 1; }}\n",
            quote(NO_GIT)
        ))
        .await
        .map(drop)
    }

    async fn send(&self, from: &Scratch) -> Result<(), String> {
        let mut parts = from.parts().await;
        let mut whole = false;
        let never = CancellationToken::new();
        while let Some((name, part)) = parts.recv().await {
            let path = format!("{EXCHANGE}/in/{name}");
            write_all(self.client, self.session, &path, None, &part, &never)
                .await
                .map_err(|e| match e {
                    BytesError::TooLarge => "the repository is too large".to_owned(),
                    BytesError::Failed(m) if m.contains("quota") => {
                        "the repository is too large for a working folder: lower code.clone_depth"
                            .to_owned()
                    }
                    e => format!("the clone could not be written: {e}"),
                })?;
            whole = name == UNPACK;
        }
        if whole {
            Ok(())
        } else {
            Err("the clone could not be read on the server".into())
        }
    }

    /// Makes the clone from `from` and checks out `work` (from the remote branch of that name when
    /// there is one, else from `base`).
    pub async fn unpack(
        &self,
        from: &Scratch,
        url: &str,
        base: &str,
        work: &str,
        resumed: bool,
        author: Option<(&str, &str)>,
    ) -> Result<(), String> {
        self.send(from).await?;
        let (name, email) = author.unwrap_or(("Neo", "neo@localhost"));
        let start = if resumed { work } else { base };
        self.sh(&format!(
            "umask 077\nfrom={EXCHANGE}/in to=.git\n. ./{EXCHANGE}/in/{UNPACK}\n\
             rm -rf {EXCHANGE}\n\
             g config core.bare false\n\
             g config remote.origin.url {url}\n\
             g config remote.origin.fetch '+refs/heads/*:refs/remotes/origin/*'\n\
             g config user.name {name}\n\
             g config user.email {email}\n\
             mkdir -p .git/info\nprintf {exclude} > .git/info/exclude\n\
             g symbolic-ref refs/remotes/origin/HEAD refs/remotes/origin/{b}\n\
             g checkout --quiet --force --no-track -B {w} refs/remotes/origin/{s}\n\
             g config branch.{w}.remote origin\n\
             g config branch.{w}.merge refs/heads/{w}\n",
            url = quote(url),
            name = quote(name),
            email = quote(email),
            exclude = quote(&EXCLUDE.replace('\n', "\\n")),
            b = quote(base),
            w = quote(work),
            s = quote(start),
        ))
        .await
        .map(drop)
    }

    /// The set-up script of the environment, in the clone. `Err`: the end of what it wrote.
    pub async fn setup(
        &self,
        command: &str,
        net: &NetSettings,
        env: Value,
        timeout: Duration,
    ) -> Result<(), String> {
        let mut args = json!({"command": command, "timeout_s": timeout.as_secs(), "envk": env});
        neo_tools::proxy::net_arg(&mut args, net);
        match self.call(args, timeout).await? {
            (true, _) => Ok(()),
            (false, text) if text.is_empty() => Err("the set-up script failed".into()),
            (false, text) => Err(text),
        }
    }

    pub async fn changes(&self, base: &str, work: &str) -> Result<Changes, String> {
        let out = self
            .sh(&format!(
                "g symbolic-ref --quiet --short HEAD || echo\n\
                 g status --porcelain --untracked-files=all | wc -l\n\
                 g rev-list --count refs/heads/{w} --not --remotes=origin 2>/dev/null || echo 0\n\
                 {}\
                 g diff --cached --numstat --no-renames $mb | head -n {}\n",
                since_base(base),
                FILES_SHOWN + 1,
                w = quote(work),
            ))
            .await?;
        let mut lines = out.lines();
        let mut next = || lines.next().unwrap_or("").trim().to_owned();
        let mut c = Changes {
            branch: next(),
            uncommitted: next().parse().unwrap_or(0),
            unpushed: next().parse().unwrap_or(0),
            ..Changes::default()
        };
        for l in lines {
            let mut f = l.splitn(3, '\t');
            if let (Some(a), Some(r), Some(p)) = (f.next(), f.next(), f.next()) {
                // A binary file counts `-`.
                c.files
                    .push((p.to_owned(), a.parse().unwrap_or(0), r.parse().unwrap_or(0)));
            }
        }
        c.more_files = c.files.len() > FILES_SHOWN;
        c.files.truncate(FILES_SHOWN);
        Ok(c)
    }

    /// The changes of one file since the base branch, as a unified diff.
    pub async fn diff(&self, base: &str, path: &str) -> Result<String, String> {
        self.sh(&format!(
            "{}g diff --cached --no-color --no-renames $mb -- {}\n",
            since_base(base),
            quote(&format!(":(top,literal){path}")),
        ))
        .await
    }

    /// Commits everything that is not, on the work branch.
    pub async fn commit_all(&self, work: &str, message: &str) -> Result<(), String> {
        self.sh(&format!(
            "[ \"$(g symbolic-ref --quiet --short HEAD)\" = {w} ] || {{ echo 'the folder is on another branch'; exit 1; }}\n\
             g add -A\n\
             g diff --cached --quiet || g commit --quiet --no-verify -m {m}\n",
            w = quote(work),
            m = quote(message),
        ))
        .await
        .map(drop)
    }

    /// Writes the commits the remote lacks into a file of the server. `None`: there are none.
    pub async fn bundle(&self, work: &str, to: &Path) -> Result<Option<Pushed>, String> {
        let out = self
            .sh(&format!(
                "rm -rf {EXCHANGE}; mkdir -p {EXCHANGE}\n\
                 g rev-parse --verify --quiet refs/heads/{w} || {{ echo 'the work branch does not exist any more'; exit 1; }}\n\
                 g rev-parse --verify --quiet refs/remotes/origin/{w} || echo none\n\
                 n=$(g rev-list --count refs/heads/{w} --not --remotes=origin)\necho \"$n\"\n\
                 g merge-base --is-ancestor refs/remotes/origin/{w} refs/heads/{w} 2>/dev/null && echo forward || echo apart\n\
                 [ \"$n\" = 0 ] || g bundle create --quiet {EXCHANGE}/out refs/heads/{w} --not --remotes=origin\n",
                w = quote(work),
            ))
            .await?;
        let l: Vec<&str> = out.lines().map(str::trim).collect();
        let [tip, remote, count, how, ..] = l.as_slice() else {
            return Err("git gave an unreadable answer in the working folder".into());
        };
        let pushed = Pushed {
            tip: (*tip).to_owned(),
            remote: (*remote != "none").then(|| (*remote).to_owned()),
            commits: count.parse().unwrap_or(0),
            rewritten: *how == "apart" && *remote != "none",
        };
        if pushed.commits == 0 {
            return Ok(None);
        }
        let got = self.receive(to).await;
        let _ = self.sh(&format!("rm -rf {EXCHANGE}\n")).await;
        got.map(|()| Some(pushed))
    }

    async fn receive(&self, to: &Path) -> Result<(), String> {
        let lost = |_| "the work could not be written on the server".to_owned();
        let mut f = tokio::fs::File::create(to).await.map_err(lost)?;
        let path = format!("{EXCHANGE}/out");
        let never = CancellationToken::new();
        let mut at = 0u64;
        loop {
            let c = read_chunk(self.client, self.session, &path, at, BUNDLE_MAX, &never)
                .await
                .map_err(|e| match e {
                    BytesError::TooLarge => "this push is too large (over 512 MB)".to_owned(),
                    e => format!("the work could not be read: {e}"),
                })?;
            f.write_all(&c.data).await.map_err(lost)?;
            at += c.data.len() as u64;
            if c.eof {
                break;
            }
        }
        f.flush().await.map_err(lost)
    }

    /// The remote now holds `tip` under the work branch.
    pub async fn pushed(&self, work: &str, tip: &str) -> Result<(), String> {
        self.sh(&format!(
            "g update-ref refs/remotes/origin/{} {}\n",
            quote(work),
            quote(tip)
        ))
        .await
        .map(drop)
    }

    /// The folder becomes `origin/<work>` as it is now, whatever was left in it.
    pub async fn follow(&self, work: &str) -> Result<(), String> {
        self.sh(&format!(
            "g checkout --quiet --force -B {w} refs/remotes/origin/{w}\n",
            w = quote(work)
        ))
        .await
        .map(drop)
    }

    /// Updates `origin/*` from what the server fetched, and moves the work branch forward when that
    /// loses nothing. Says how the branch stands then.
    pub async fn update(&self, from: &Scratch, base: &str, work: &str) -> Result<String, String> {
        self.send(from).await?;
        self.sh(&format!(
            "from={EXCHANGE}/in to={EXCHANGE}/r.git\n. ./{EXCHANGE}/in/{UNPACK}\n\
             g fetch --quiet --no-tags --update-shallow \
             \"$PWD/{EXCHANGE}/r.git\" '+refs/remotes/origin/*:refs/remotes/origin/*'\n\
             rm -rf {EXCHANGE}\n\
             if g rev-parse --verify --quiet refs/remotes/origin/{w} >/dev/null; then\n\
             if [ \"$(g symbolic-ref --quiet --short HEAD)\" = {w} ]; then \
             g merge --quiet --ff-only refs/remotes/origin/{w} >/dev/null 2>&1 || true; fi\n\
             set -- $(g rev-list --left-right --count refs/heads/{w}...refs/remotes/origin/{w})\n\
             echo {w}\": $1 commit(s) to push, $2 commit(s) to merge from origin/\"{w}\n\
             fi\n\
             set -- $(g rev-list --left-right --count refs/heads/{w}...refs/remotes/origin/{b})\n\
             echo \"origin/\"{b}\": $2 commit(s) not in \"{w}\n",
            w = quote(work),
            b = quote(base),
        ))
        .await
    }
}

/// What a bundle holds.
#[derive(Debug)]
pub struct Pushed {
    pub tip: String,
    /// The remote work branch as the clone knows it.
    pub remote: Option<String>,
    pub commits: usize,
    /// The history was rewritten (rebase, amend): the push replaces the remote branch.
    pub rewritten: bool,
}
