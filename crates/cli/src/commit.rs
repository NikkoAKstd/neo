//! `neo commit`: the model writes the message of a commit from its diff; the person accepts it, edits it
//! or asks for another. Git runs here, as they would run it (hooks, signature, identity): neo never adds
//! an option that skips a check, and nothing is committed before the answer.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use neo_core::sensitive::is_sensitive_path;
use neo_server::methods::extras;
use serde_json::{json, Map, Value};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::args::CommitArgs;
use crate::engine::{home_dir, Engine, Tools};
use crate::render::{put, Sink};
use crate::term::{Input, Pick, Terminal};
use crate::ui::{self, Style, Tone};
use crate::{cli_err, CliError, Result};

/// What the template reads of a diff (`methods::extras`), its own marks included.
const DIFF_CHARS: usize = 11_500;
/// `git diff` output beyond this is not read: the list of files says the rest.
const DIFF_BYTES: usize = 4 * 1024 * 1024;
const STAT_CHARS: usize = 2_500;
/// Exit code when the person says no.
const REFUSED: u8 = 1;

const COMMIT: &str = "commit";
const EDIT: &str = "edit, then commit";
const ANOTHER: &str = "write another one";
const CANCEL: &str = "cancel";

fn git(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).args(args).kill_on_drop(true);
    c
}

/// The output of a `git` that only reads.
async fn read(dir: &Path, args: &[&str]) -> Result<String> {
    let got = git(dir, args)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| CliError(format!("git: {e}")))?;
    if !got.status.success() {
        let why = String::from_utf8_lossy(&got.stderr);
        let why = why.trim().trim_start_matches("fatal: ");
        return Err(CliError(format!("git: {why}")));
    }
    let end = got.stdout.len().min(DIFF_BYTES);
    Ok(String::from_utf8_lossy(&got.stdout[..end]).into_owned())
}

/// What goes to the model, and how many files are in the commit.
struct Changes {
    diff: String,
    recent: String,
    files: usize,
}

async fn changes(dir: &Path, all: bool) -> Result<Changes> {
    // Outside a repository, `git diff` compares folders and complains about its options.
    read(dir, &["rev-parse", "--git-dir"]).await?;
    let head = read(dir, &["rev-parse", "--verify", "-q", "HEAD"]).await;
    // `-a` compares the files with the last commit; the first commit has only its index.
    let against = if all && head.is_ok() {
        "HEAD"
    } else {
        "--cached"
    };
    let base = [
        "diff",
        against,
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        // `diff.relative` would name the files from here, and the ones to hide are named from the top.
        "--no-relative",
    ];
    let with = |more: &[&str]| -> Vec<String> {
        base.iter().chain(more).map(|s| (*s).to_owned()).collect()
    };
    let run = |args: Vec<String>| async move {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        read(dir, &args).await
    };
    let names = run(with(&["--name-only", "--no-renames", "-z"])).await?;
    let names: Vec<&str> = names.split('\0').filter(|n| !n.is_empty()).collect();
    if names.is_empty() {
        return Err(CliError(
            if all {
                "nothing to commit: no followed file has changed"
            } else {
                "nothing is staged: `git add` the changes first, or use `neo commit -a`"
            }
            .into(),
        ));
    }
    let stat = run(with(&["--stat=100", "--stat-count=60"])).await?;
    let hidden: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| is_sensitive_path(n))
        .collect();
    let mut patch = with(&["-M", "--src-prefix=a/", "--dst-prefix=b/", "--", ":/"]);
    patch.extend(hidden.iter().map(|n| format!(":(top,exclude,literal){n}")));
    let patch = if hidden.len() == names.len() {
        String::new()
    } else {
        run(patch).await?
    };
    let mut diff = format!("Files:\n{}\n", cut(stat.trim_end(), STAT_CHARS));
    if !hidden.is_empty() {
        diff.push_str(&format!(
            "({} may hold secrets: content not shown)\n",
            cut(&hidden.join(", "), 500)
        ));
    }
    diff.push('\n');
    let left = DIFF_CHARS.saturating_sub(diff.chars().count());
    diff.push_str(&fit(&neo_core::redact::redact(&patch), left));
    let recent = match head {
        Ok(_) => read(dir, &["log", "-12", "--no-merges", "--format=%s"]).await?,
        Err(_) => String::new(),
    };
    Ok(Changes {
        diff,
        recent,
        files: names.len(),
    })
}

fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max.saturating_sub(8)).collect();
    format!("{kept}\n[cut]\n")
}

/// A diff in at most `max` characters: every file keeps a share, and what the small ones leave goes to the
/// others. The first file alone would otherwise hide all that follows.
fn fit(patch: &str, max: usize) -> String {
    let mut files: Vec<String> = Vec::new();
    for line in patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") || files.is_empty() {
            files.push(String::new());
        }
        if let Some(f) = files.last_mut() {
            f.push_str(line);
        }
    }
    let sizes: Vec<usize> = files.iter().map(|f| f.chars().count()).collect();
    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_by_key(|i| sizes[*i]);
    let (mut left, mut share) = (max, vec![0; files.len()]);
    for (done, i) in order.iter().enumerate() {
        share[*i] = sizes[*i].min(left / (files.len() - done));
        left -= share[*i];
    }
    files
        .iter()
        .zip(share)
        // A few characters of a file say nothing that the list of files does not.
        .filter(|(f, n)| *n >= 80 || f.chars().count() <= *n)
        .map(|(f, n)| cut(f, n))
        .collect()
}

/// The answer as a commit message: no control character (it is shown, then stored), no blank edge.
fn clean(answer: &str) -> String {
    let lines: Vec<String> = answer
        .lines()
        .map(|l| {
            let l: String = l.chars().filter(|c| !c.is_control()).collect();
            l.trim_end().to_owned()
        })
        .collect();
    lines.join("\n").trim().to_owned()
}

/// Who writes: the engine of this machine, or a server.
enum Writer {
    Here {
        engine: Box<Engine>,
        model: String,
    },
    There {
        address: String,
        profile: Option<String>,
        term: Arc<dyn Terminal>,
    },
}

impl Writer {
    async fn new(args: &CommitArgs, term: &Arc<dyn Terminal>) -> Result<Writer> {
        if let Some(address) = &args.server {
            return Ok(Writer::There {
                address: address.clone(),
                profile: args.profile.clone(),
                term: term.clone(),
            });
        }
        let home = home_dir()?;
        let config = Engine::load_config(&home)?;
        let engine = Engine::with_tools(config, &home, term.clone(), Tools::Off).await?;
        let profile = args.profile.as_deref();
        let model = match &args.model {
            Some(m) => engine.validate_model(m, profile)?,
            None => {
                let choice = engine.state.sessions.choose_profile(profile);
                choice.map_err(|e| CliError(e.message))?.model
            }
        };
        Ok(Writer::Here {
            engine: Box::new(engine),
            model,
        })
    }

    async fn write(&self, vars: &Map<String, Value>) -> Result<String> {
        let text = match self {
            Writer::Here { engine, model } => {
                extras::commit_message(&engine.state.sessions, model, vars)
                    .await
                    .map_err(CliError)?
            }
            Writer::There {
                address,
                profile,
                term,
            } => {
                let mut params = json!({"template": "commit_message", "variables": vars});
                if let Some(p) = profile {
                    params["profile"] = json!(p);
                }
                let got =
                    Box::pin(crate::remote::ask(address, term, "llm.oneshot", params)).await?;
                got["text"].as_str().unwrap_or_default().to_owned()
            }
        };
        let text = clean(&text);
        if text.is_empty() {
            return Err(CliError("the model wrote an empty message".into()));
        }
        Ok(text)
    }

    async fn close(self) {
        if let Writer::Here { engine, .. } = self {
            engine.shutdown().await;
        }
    }
}

pub async fn run(args: CommitArgs, dir: &Path, term: Arc<dyn Terminal>, out: Sink) -> Result<u8> {
    if !args.yes && !args.print && !term.interactive() {
        return Err(CliError(
            "no terminal to accept the message: use --yes (commit) or --print (only the message)"
                .into(),
        ));
    }
    let found = changes(dir, args.all).await?;
    let writer = Writer::new(&args, &term).await?;
    let done = propose(&args, dir, &found, &writer, term, out).await;
    writer.close().await;
    done
}

async fn propose(
    args: &CommitArgs,
    dir: &Path,
    found: &Changes,
    writer: &Writer,
    term: Arc<dyn Terminal>,
    out: Sink,
) -> Result<u8> {
    let st = Style::stderr();
    let mut vars = Map::new();
    vars.insert("diff".into(), json!(found.diff));
    vars.insert("recent_commits".into(), json!(found.recent));
    vars.insert("hint".into(), json!(args.hint.join(" ")));
    loop {
        if !args.print {
            let s = if found.files == 1 { "" } else { "s" };
            term.say(&st.dim(&format!("  reading {} file{s}…\n", found.files)));
        }
        let message = writer.write(&vars).await?;
        if args.print {
            put(&out, &format!("{message}\n"));
            return Ok(0);
        }
        let lines: Vec<String> = message.lines().map(str::to_owned).collect();
        term.say(&ui::card(st, Tone::Accent, "commit message", &lines));
        let choice = if args.yes {
            COMMIT
        } else {
            choose(&term, st).await
        };
        match choice {
            COMMIT => return commit(dir, args.all, &message, false).await,
            EDIT => return commit(dir, args.all, &message, true).await,
            ANOTHER => {
                vars.insert("avoid".into(), json!(message));
            }
            _ => {
                term.say("nothing was committed\n");
                return Ok(REFUSED);
            }
        }
    }
}

async fn choose(term: &Arc<dyn Terminal>, st: Style) -> &'static str {
    let choices = [COMMIT, EDIT, ANOTHER, CANCEL];
    let items = choices.map(str::to_owned);
    match term.select(&items, 0, st).await {
        Pick::Chosen(i) => return choices.get(i).copied().unwrap_or(CANCEL),
        Pick::Cancelled => return CANCEL,
        Pick::Unsupported => {}
    }
    loop {
        let asked = "[y] commit  [e] edit  [r] another one  [n] cancel: ";
        let Input::Line(l) = term.read_line(asked, false).await else {
            return CANCEL;
        };
        match l.trim().to_lowercase().as_str() {
            "y" | "yes" | "1" => return COMMIT,
            "e" | "edit" | "2" => return EDIT,
            "r" | "3" => return ANOTHER,
            "n" | "no" | "4" => return CANCEL,
            _ => {}
        }
    }
}

/// `git commit`, on the person's terminal: their hooks, their signature, their editor. Its exit code is
/// ours, and it says itself what went wrong.
async fn commit(dir: &Path, all: bool, message: &str, edit: bool) -> Result<u8> {
    let mut c = git(dir, &["commit"]);
    if all {
        c.arg("-a");
    }
    if edit {
        // The editor needs the keyboard, so the message is an argument.
        c.arg("-e").arg(format!("--message={message}"));
    } else {
        c.args(["-F", "-"]).stdin(Stdio::piped());
    }
    let mut child = c.spawn().map_err(|e| CliError(format!("git: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        // A refusal before it reads the message (nothing staged any more) is said by its exit code.
        let _ = stdin.write_all(message.as_bytes()).await;
    }
    let status = child.wait().await.map_err(cli_err)?;
    Ok(status
        .code()
        .and_then(|c| u8::try_from(c).ok())
        .unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_big_file_does_not_hide_the_others() {
        let big = format!("diff --git a/lock b/lock\n{}", "+x\n".repeat(5_000));
        let small = "diff --git a/z.rs b/z.rs\n+fn z() {}\n";
        let got = fit(&format!("{big}{small}"), 1_000);
        assert!(got.contains("fn z()"), "{got}");
        assert!(got.contains("[cut]"));
        assert!(got.chars().count() <= 1_010, "{}", got.chars().count());
        assert_eq!(fit(small, 1_000), small);
        assert_eq!(fit("", 1_000), "");
    }

    #[test]
    fn a_message_cannot_drive_the_terminal() {
        assert_eq!(
            clean("\n feat: x\u{1b}[2J \r\n\nbody\t1  \n\n"),
            "feat: x[2J\n\nbody1"
        );
    }
}
