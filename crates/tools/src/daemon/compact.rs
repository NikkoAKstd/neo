//! Shorter command output for the model, with [rtk](https://github.com/rtk-ai/rtk) (its Apache-2.0
//! edition), shipped with neo at a fixed version.
//!
//! The command the model asked for, already approved as it was written, is handed to `rtk rewrite`
//! INSIDE the confinement of the call, then run in its rewritten form (`cargo test` becomes
//! `rtk cargo test`). When rtk has nothing for it, refuses it (a redirect, `$(…)`, a pipe it cannot
//! follow) or fails, the original command runs. Exit codes are those of the original command.
//!
//! Only the commands of the model: the server reads the output of its own (git, Code mode, hooks,
//! scheduled scripts) and scripts read theirs, so those are never shortened.
//!
//! rtk keeps the full output it cut in `~/.local/share/rtk` of the account the command runs under,
//! two days at most: `rtk recall <id>` shows it again, without a card since it only reads what that
//! account already saw ([`recall`]). It never sends anything (`RTK_TELEMETRY_DISABLED`).

use std::path::{Path, PathBuf};

/// The folder of rtk, seen from the folder of `neo-toolrunner`.
const BESIDE_THE_DAEMON: &str = "../libexec/neo/rtk";

/// `$1`: the command, `$2`: our `config.toml`, put where rtk reads it (another place would take
/// `XDG_CONFIG_HOME`, which git and others read too). 0 and 3 both mean "rewritten" (3: rtk leaves
/// the approval to its host, which has already happened).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) const SCRIPT: &str = r#"c=$HOME/.config/rtk/config.toml
cmp -s "$2" "$c" || { mkdir -p "${c%/*}" && cp "$2" "$c.$$" && mv -f "$c.$$" "$c"; } 2>/dev/null
r=$(rtk rewrite -- "$1" 2>/dev/null)
case $? in 0 | 3) [ -n "$r" ] && exec /bin/sh -c "$r" ;; esac
exec /bin/sh -c "$1""#;

/// The arguments of `rtk` when `command` is exactly `rtk recall <id> [--full] [--from N] [--lines N]`.
/// The server asks no approval for it and the daemon then runs OUR rtk with these arguments, without
/// a shell: whatever else is written, or is called `rtk`, goes through the ordinary way.
pub fn recall(command: &str) -> Option<Vec<String>> {
    let words: Vec<&str> = command.trim().split(' ').collect();
    let [a, b, id, rest @ ..] = words.as_slice() else {
        return None;
    };
    let hex = (4..=64).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_hexdigit());
    if (*a, *b) != ("rtk", "recall") || !hex {
        return None;
    }
    let mut rest = rest.iter();
    while let Some(w) = rest.next() {
        match *w {
            "--full" => {}
            "--from" | "--lines" => {
                let n = rest.next()?;
                if n.is_empty() || n.len() > 9 || !n.bytes().all(|c| c.is_ascii_digit()) {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(words[1..].iter().map(|w| w.to_string()).collect())
}

/// A folder holding `rtk` and its `config.toml` (the commands left alone).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compactor {
    dir: PathBuf,
}

impl Compactor {
    /// `None` when `dir` holds no runnable rtk: output is then never shortened.
    pub fn at(dir: &Path) -> Option<Compactor> {
        let dir = std::fs::canonicalize(dir).ok()?;
        // A folder that cannot be written in `PATH` as it is.
        if dir.to_str().is_none_or(|d| d.contains(':')) {
            return None;
        }
        is_program(&dir.join("rtk")).then_some(Compactor { dir })
    }

    /// The rtk installed with this daemon.
    pub fn installed() -> Option<Compactor> {
        let exe = std::env::current_exe().ok()?;
        Compactor::at(&exe.parent()?.join(BESIDE_THE_DAEMON))
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(super) fn config(&self) -> PathBuf {
        self.dir.join("config.toml")
    }

    pub(super) fn program(&self) -> String {
        format!("{}/rtk", self.dir.display())
    }

    /// Variables of the call, given the `PATH` it would have had. Ours comes first: the version neo
    /// was tested with, whatever else is installed.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(super) fn env(&self, path: &str) -> [(&'static str, String); 2] {
        [
            ("PATH", format!("{}:{path}", self.dir.display())),
            ("RTK_TELEMETRY_DISABLED", "1".to_string()),
        ]
    }
}

#[cfg(unix)]
fn is_program(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_program(_: &Path) -> bool {
    false
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    use super::*;

    /// A fake rtk: `rewrite` answers `code` and prints `printed`; anything else says it ran.
    fn fake(code: i32, printed: &str) -> (tempfile::TempDir, Compactor) {
        let dir = tempfile::tempdir().unwrap();
        let rtk = dir.path().join("rtk");
        std::fs::write(
            &rtk,
            format!(
                "#!/bin/sh\n[ \"$1\" = rewrite ] || {{ echo \"short: $*\"; exit 7; }}\n\
                 [ \"$(cat \"$HOME/.config/rtk/config.toml\")\" = ours ] || exit 1\n\
                 printf '%s' '{printed}'\nexit {code}\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&rtk, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.path().join("config.toml"), "ours\n").unwrap();
        std::fs::create_dir(dir.path().join("home")).unwrap();
        let c = Compactor::at(dir.path()).unwrap();
        (dir, c)
    }

    fn run(c: &Compactor, command: &str) -> (String, i32) {
        let out = Command::new("/bin/sh")
            .args(["-c", SCRIPT, "sh", command])
            .arg(c.config())
            .env_clear()
            .env("HOME", c.dir.join("home"))
            .envs(c.env("/usr/bin:/bin"))
            .output()
            .unwrap();
        (
            String::from_utf8(out.stdout).unwrap(),
            out.status.code().unwrap(),
        )
    }

    #[test]
    fn a_rewritten_command_runs_shortened_and_keeps_its_exit_code() {
        for code in [0, 3] {
            let (_d, c) = fake(code, "rtk cargo test");
            assert_eq!(run(&c, "cargo test"), ("short: cargo test\n".into(), 7));
        }
    }

    #[test]
    fn without_a_rewrite_the_original_command_runs_as_it_was_written() {
        for (code, printed) in [(1, ""), (2, "no"), (3, ""), (127, "rtk ls")] {
            let (_d, c) = fake(code, printed);
            assert_eq!(
                run(&c, "printf '%s' \"a  'b'\" \"$0\"; exit 5"),
                ("a  'b'/bin/sh".into(), 5),
                "{code} {printed}"
            );
        }
    }

    #[test]
    fn a_home_that_cannot_be_written_does_not_stop_the_command() {
        let (_d, c) = fake(1, "");
        std::fs::write(c.dir.join("home/.config"), "a file").unwrap();
        assert_eq!(run(&c, "echo there"), ("there\n".into(), 0));
    }

    #[test]
    fn a_folder_without_a_runnable_rtk_is_no_compactor() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Compactor::at(dir.path()), None);
        std::fs::write(dir.path().join("rtk"), "").unwrap();
        assert_eq!(Compactor::at(dir.path()), None);
        assert_eq!(Compactor::at(&dir.path().join("absent")), None);
    }

    #[test]
    fn only_a_plain_recall_is_a_recall() {
        for (command, args) in [
            ("rtk recall 70225f4458a83f44", 2),
            (" rtk recall 70225f44 --full\n", 3),
            ("rtk recall 70225f44 --from 10 --lines 200", 6),
        ] {
            assert_eq!(recall(command).map(|a| a.len()), Some(args), "{command}");
        }
        for command in [
            "rtk recall",
            "rtk recall --list",
            "rtk recall 70225f44; rm -rf x",
            "rtk recall 70225f44\nrm -rf x",
            "rtk recall 70225f44 && id",
            "rtk recall $(id)",
            "rtk recall 70225f44 > f",
            "rtk recall 70225f44 --from",
            "rtk recall 70225f44 --lines x",
            "rtk  recall 70225f44",
            "rtk run id",
            "/tmp/rtk recall 70225f44",
            "PATH=/tmp rtk recall 70225f44",
        ] {
            assert_eq!(recall(command), None, "{command}");
        }
    }
}
