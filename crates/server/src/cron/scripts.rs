//! Scripts of a cron job (`script`, `no_agent`, `monitor` of `cronjob_manage`).
//!
//! The risk of "a job that runs code without a person" is code CHOSEN BY THE AGENT. Here the agent
//! chooses nothing but a NAME: the code is a file a human put in `<data dir>/cron-scripts/`, a
//! folder no tool of the agent can reach (the tool daemon is another user and sees only its
//! workspaces). So:
//!
//! - a name is `[A-Za-z0-9._-]{1,64}` ending in `.sh` or `.py`: never a path;
//! - the file must be a regular file (not a link), owned by the server's user or root, not writable
//!   by group or others, at most 16 KiB, valid UTF-8; its content hash is shown on the approval card
//!   with the beginning of the script, and the hash is judged again when the run starts (a file
//!   changed after the card is another script: the run says so and does not start it);
//! - it runs in the TOOL DAEMON's sandbox (own cgroup, no host paths, the network policy
//!   `tools.network`), in the run's own session workspace, with a time limit and a bounded output;
//! - its output is DATA: masked of secrets, bounded, and given to the model as untrusted text.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use base64::Engine;
use neo_tools::client::ToolClient;
use neo_tools::wire::Limits;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

/// Largest script, in bytes (it travels as the stdin of the interpreter inside one command).
pub const SCRIPT_MAX: u64 = 16 * 1024;
/// How many lines of a script the approval card shows.
pub const CARD_LINES: usize = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Sh,
    Py,
}

#[derive(Debug, Clone)]
pub struct Script {
    pub name: String,
    pub body: String,
    /// First 12 hex characters of the SHA-256 of the file.
    pub hash: String,
    pub kind: Kind,
}

pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("cron-scripts")
}

pub fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && (n.ends_with(".sh") || n.ends_with(".py"))
        && !n.starts_with('.')
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The script `name` of the folder, or why it cannot be used. Reads the file once: what is checked
/// is what is returned.
pub fn load(data_dir: &Path, name: &str) -> Result<Script, String> {
    if !valid_name(name) {
        return Err(
            "a script is a file NAME like `digest.py` or `check.sh` (letters, digits, `.`, `_`, `-`) \
             from the cron-scripts folder, never a path"
                .into(),
        );
    }
    let path = dir(data_dir).join(name);
    let meta = std::fs::symlink_metadata(&path).map_err(|_| {
        format!("script `{name}` was not found in the cron-scripts folder (a person has to put it there)")
    })?;
    if !meta.file_type().is_file() {
        return Err(format!("script `{name}` is not a regular file"));
    }
    // SAFETY-relevant: only a trusted owner, and nobody else may modify it.
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    if meta.uid() != me && meta.uid() != 0 {
        return Err(format!("script `{name}` belongs to another user: refused"));
    }
    if meta.mode() & 0o022 != 0 {
        return Err(format!(
            "script `{name}` is writable by group or others: refused"
        ));
    }
    if meta.len() > SCRIPT_MAX {
        return Err(format!("script `{name}` is larger than {SCRIPT_MAX} bytes"));
    }
    let bytes = std::fs::read(&path).map_err(|_| format!("script `{name}` could not be read"))?;
    let body = String::from_utf8(bytes.clone())
        .map_err(|_| format!("script `{name}` is not UTF-8 text"))?;
    let digest = Sha256::digest(&bytes);
    let hash: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    Ok(Script {
        name: name.to_owned(),
        body,
        hash,
        kind: if name.ends_with(".py") {
            Kind::Py
        } else {
            Kind::Sh
        },
    })
}

/// `name#hash` as stored with what uses it: the script as it is NOW, which must be the file whose
/// content the approval card showed.
pub fn load_pinned(data_dir: &Path, pinned: &str) -> Result<Script, String> {
    let (name, hash) = pinned.split_once('#').unwrap_or((pinned, ""));
    let sc = load(data_dir, name)?;
    if sc.hash != hash {
        return Err(format!(
            "script `{name}` changed since it was approved (approved {hash}\u{2026}, now {}\u{2026}): it was not run; \
             ask again to approve the new content",
            sc.hash
        ));
    }
    Ok(sc)
}

impl Script {
    /// What the approval card shows: name, hash, size and the first lines.
    pub fn card(&self) -> String {
        let lines: Vec<&str> = self.body.lines().collect();
        let mut shown: Vec<&str> = lines.iter().take(CARD_LINES).copied().collect();
        if lines.len() > CARD_LINES {
            shown.push("...");
        }
        format!(
            "{} (sha256 {}…, {} bytes, {} lines)\n{}",
            self.name,
            self.hash,
            self.body.len(),
            lines.len(),
            shown.join("\n")
        )
    }

    /// The command that runs it in the daemon: the body as the interpreter's stdin, so nothing is
    /// written anywhere and the daemon needs no access to the server's folder.
    pub fn command(&self) -> String {
        let b64 = base64::engine::general_purpose::STANDARD.encode(self.body.as_bytes());
        let interp = match self.kind {
            Kind::Sh => "/bin/sh -s",
            Kind::Py => "python3 -I -",
        };
        format!("printf '%s' '{b64}' | base64 -d | {interp}")
    }
}

/// What a script did: whether it succeeded, and its (bounded) output.
pub struct Outcome {
    pub ok: bool,
    pub output: String,
}

/// Runs `script` in the daemon for the session `session` (the run's own workspace).
pub async fn run(
    client: &ToolClient,
    net: &neo_core::netpolicy::NetSettings,
    session: &str,
    script: &Script,
    timeout_s: u64,
    max_output: usize,
    cancel: &CancellationToken,
) -> Result<Outcome, String> {
    let mut args = json!({"command": script.command(), "timeout_s": timeout_s});
    neo_tools::proxy::net_arg(&mut args, net);
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    let call_id = format!("cron-script-{}", script.hash);
    let out = client
        .exec_with_cancel(
            session,
            &call_id,
            "shell_exec",
            args,
            Limits {
                timeout_s,
                max_output,
            },
            tx,
            cancel,
        )
        .await;
    match out {
        Ok(o) => Ok(Outcome {
            ok: true,
            output: bound(&o.content, max_output),
        }),
        Err(neo_tools::client::ToolError::Failed(m)) => Ok(Outcome {
            ok: false,
            output: bound(&m, max_output),
        }),
        Err(e) => Err(format!("the script could not run ({e})")),
    }
}

fn bound(s: &str, max: usize) -> String {
    let masked = crate::agent_tools::redact::redact_derived(s);
    if masked.len() <= max {
        return masked;
    }
    let mut end = max;
    while !masked.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[output truncated]", &masked[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn put(d: &Path, name: &str, body: &str, mode: u32) {
        std::fs::create_dir_all(dir(d)).unwrap();
        let p = dir(d).join(name);
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn names_are_plain_file_names() {
        for ok in ["a.py", "check-1.sh", "x_y.z.py"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in [
            "",
            "a",
            "a.txt",
            "../a.py",
            "d/a.py",
            ".hidden.py",
            "a b.py",
            "a\n.py",
            &"x".repeat(70),
        ] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn only_a_safe_regular_file_loads_and_the_hash_follows_the_content() {
        let d = tempfile::tempdir().unwrap();
        put(d.path(), "ok.sh", "echo hi\n", 0o644);
        let s = load(d.path(), "ok.sh").unwrap();
        assert_eq!(s.kind, Kind::Sh);
        assert_eq!(s.hash.len(), 12);
        put(d.path(), "ok.sh", "echo changed\n", 0o644);
        assert_ne!(load(d.path(), "ok.sh").unwrap().hash, s.hash);
        // Writable by others, too big, not UTF-8, missing, a link, a directory.
        put(d.path(), "open.sh", "x", 0o666);
        assert!(load(d.path(), "open.sh").unwrap_err().contains("writable"));
        put(
            d.path(),
            "big.py",
            &"x".repeat(SCRIPT_MAX as usize + 1),
            0o644,
        );
        assert!(load(d.path(), "big.py").unwrap_err().contains("larger"));
        std::fs::write(dir(d.path()).join("bin.py"), [0xff, 0xfe]).unwrap();
        assert!(load(d.path(), "bin.py").unwrap_err().contains("UTF-8"));
        assert!(load(d.path(), "none.py").unwrap_err().contains("not found"));
        std::os::unix::fs::symlink("ok.sh", dir(d.path()).join("link.sh")).unwrap();
        assert!(load(d.path(), "link.sh").unwrap_err().contains("regular"));
        std::fs::create_dir(dir(d.path()).join("d.sh")).unwrap();
        assert!(load(d.path(), "d.sh").unwrap_err().contains("regular"));
    }

    #[test]
    fn the_command_carries_the_body_in_base64_into_the_interpreter() {
        let s = Script {
            name: "a.py".into(),
            body: "print('é')\n".into(),
            hash: "0".repeat(12),
            kind: Kind::Py,
        };
        let c = s.command();
        assert!(
            c.starts_with("printf '%s' '") && c.ends_with("| base64 -d | python3 -I -"),
            "{c}"
        );
        // Nothing of the script can break out of the quotes.
        let b64 = c.split('\'').nth(3).unwrap();
        assert!(b64
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '=')));
        let back = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap();
        assert_eq!(back, s.body.as_bytes());
        assert!(s.card().contains("print('é')") && s.card().contains("sha256"));
    }
}
