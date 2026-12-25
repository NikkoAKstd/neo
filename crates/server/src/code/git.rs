//! The exchanges with the remote, run by the SERVER in a throw-away bare repository. The token stays in
//! this process and its `git` child: it never reaches the tool daemon, where the agent's commands run.
//! What crosses to the workspace is the files of that repository; what comes back is a git bundle.
//!
//! Nothing of the repository is executed or checked out here: no hook, no filter, no user configuration.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use base64::Engine;
use neo_plugins::{noninteractive_git_env, resolve_git_executable};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

use super::forge::Access;
use crate::rest::git::quote;

/// Size of one part of a file sent to the workspace (under the daemon's limit for one file).
const PART: usize = 8 * 1024 * 1024;
const OUTPUT_MAX: usize = 256 * 1024;

/// The variables of the server a `git` child may see: none of its secrets.
const PASSED: &[&str] = &[
    "PATH",
    "LANG",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "GIT_SSL_CAINFO",
];

/// A bare repository in a folder of its own, removed when dropped.
pub struct Scratch {
    dir: PathBuf,
    url: String,
    /// `Authorization` header of the remote (never in an argument).
    auth: String,
    secret: String,
    /// The forge, for a person.
    name: &'static str,
    timeout: Duration,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn available() -> bool {
    resolve_git_executable().is_some()
}

impl Scratch {
    pub async fn new(
        base: &Path,
        url: String,
        access: &Access,
        timeout: Duration,
    ) -> Result<Scratch, String> {
        let dir = base.join(crate::subagents::random_hex(8));
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(&dir)
            .map_err(|_| "no room for the repository on the server".to_owned())?;
        let basic = base64::engine::general_purpose::STANDARD.encode(format!(
            "{}:{}",
            access.forge.git_user(),
            access.token
        ));
        let s = Scratch {
            dir,
            url,
            auth: format!("AUTHORIZATION: basic {basic}"),
            secret: basic,
            name: access.forge.label(),
            timeout,
        };
        s.git(&["init", "--quiet", "--bare", "--template=", "."], &[])
            .await?;
        Ok(s)
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }

    fn env(&self, more: &[(&str, &str)]) -> BTreeMap<String, String> {
        let base = PASSED
            .iter()
            .filter_map(|k| Some(((*k).to_owned(), std::env::var(k).ok()?)))
            .collect();
        let mut env = noninteractive_git_env(&base);
        env.insert("HOME".into(), self.dir.to_string_lossy().into_owned());
        let header = {
            // Only for the host of the remote.
            let host = self
                .url
                .splitn(4, '/')
                .take(3)
                .collect::<Vec<_>>()
                .join("/");
            format!("http.{host}/.extraHeader")
        };
        let mut n: usize = env
            .get("GIT_CONFIG_COUNT")
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        for (k, v) in [
            (header.as_str(), self.auth.as_str()),
            ("protocol.allow", "never"),
            ("protocol.https.allow", "always"),
            // `http://` only passes the configuration for this machine; `file` is the bundle.
            ("protocol.http.allow", "always"),
            ("protocol.file.allow", "always"),
            // An old repository of the user may not pass the check; a bundle must (see `import`).
            ("transfer.fsckObjects", "false"),
            // The server's memory is counted: one thread, small windows.
            ("pack.threads", "1"),
            ("pack.windowMemory", "32m"),
            ("core.deltaBaseCacheLimit", "32m"),
            ("core.bigFileThreshold", "16m"),
            ("gc.auto", "0"),
        ]
        .into_iter()
        .chain(more.iter().copied())
        {
            env.insert(format!("GIT_CONFIG_KEY_{n}"), k.into());
            env.insert(format!("GIT_CONFIG_VALUE_{n}"), v.into());
            n += 1;
        }
        env.insert("GIT_CONFIG_COUNT".into(), n.to_string());
        env
    }

    /// Runs `git <args>` in the folder; `Err` is what git said, without the token.
    async fn git(&self, args: &[&str], config: &[(&str, &str)]) -> Result<String, String> {
        let exe = resolve_git_executable().ok_or("git is not installed on the server")?;
        let mut cmd = tokio::process::Command::new(exe);
        cmd.args(args)
            .current_dir(&self.dir)
            .env_clear()
            .envs(self.env(config))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd
            .spawn()
            .map_err(|_| "git could not be started on the server".to_owned())?;
        // `git` runs helpers (`git-remote-https`): the whole group goes if we stop waiting.
        let group = Group(child.id());
        let (mut out, mut err) = (child.stdout.take(), child.stderr.take());
        let work = async {
            let (o, e, status) =
                tokio::join!(capped(out.as_mut()), capped(err.as_mut()), child.wait());
            (o, e, status)
        };
        let Ok((o, e, status)) = tokio::time::timeout(self.timeout, work).await else {
            drop(group);
            return Err(format!(
                "git {} took more than {} s (code.git_timeout_s)",
                args[0],
                self.timeout.as_secs()
            ));
        };
        std::mem::forget(group);
        if status.is_ok_and(|s| s.success()) {
            return Ok(o);
        }
        Err(self.explain(if e.trim().is_empty() { &o } else { &e }))
    }

    fn explain(&self, said: &str) -> String {
        let text = said.replace(&self.secret, "***");
        let low = text.to_ascii_lowercase();
        if low.contains("authentication failed")
            || low.contains("could not read username")
            || low.contains("error: 401")
        {
            return format!("{} refused the token for this repository", self.name);
        }
        if low.contains("error: 403") || low.contains("permission to") {
            return format!(
                "{} refused: the token may not write to this repository",
                self.name
            );
        }
        let line = text
            .lines()
            .filter(|l| {
                let l = l.trim();
                l.starts_with("fatal:")
                    || l.starts_with("error:")
                    || l.starts_with("remote:")
                    || l.starts_with('!')
            })
            .take(6)
            .map(str::trim)
            .collect::<Vec<_>>()
            .join("; ");
        let line = if line.is_empty() { text } else { line };
        line.trim().chars().take(600).collect()
    }

    /// The commits of these branches on the remote; a branch that does not exist is left out.
    pub async fn heads(&self, branches: &[&str]) -> Result<BTreeMap<String, String>, String> {
        let refs: Vec<String> = branches.iter().map(|b| format!("refs/heads/{b}")).collect();
        let mut args = vec!["ls-remote", "--heads", self.url.as_str()];
        args.extend(refs.iter().map(String::as_str));
        let out = self.git(&args, &[]).await?;
        Ok(out
            .lines()
            .filter_map(|l| {
                let (sha, name) = l.split_once('\t')?;
                let name = name.strip_prefix("refs/heads/")?;
                branches
                    .contains(&name)
                    .then(|| (name.to_owned(), sha.to_owned()))
            })
            .collect())
    }

    /// Brings these branches (`refs/remotes/origin/*`), with `depth` commits of history (0: all).
    pub async fn fetch(&self, branches: &[&str], depth: u32) -> Result<(), String> {
        let refs: Vec<_> = branches
            .iter()
            .map(|b| (format!("refs/heads/{b}"), (*b).to_owned()))
            .collect();
        self.fetch_refs(&refs, depth).await
    }

    /// Brings each `(reference there, branch of `origin` here)`.
    pub async fn fetch_refs(&self, refs: &[(String, String)], depth: u32) -> Result<(), String> {
        let depth = format!("--depth={depth}");
        let refs: Vec<String> = refs
            .iter()
            .map(|(there, here)| format!("+{there}:refs/remotes/origin/{here}"))
            .collect();
        let mut args = vec!["fetch", "--quiet", "--no-tags"];
        if depth != "--depth=0" {
            args.push(&depth);
        }
        args.push(&self.url);
        args.extend(refs.iter().map(String::as_str));
        self.git(&args, &[]).await.map(drop)
    }

    /// The commit of a branch of `origin` brought here.
    pub async fn commit(&self, branch: &str) -> Result<String, String> {
        let name = format!("refs/remotes/origin/{branch}^{{commit}}");
        let out = self.git(&["rev-parse", "--verify", &name], &[]).await?;
        Ok(out.trim().to_owned())
    }

    /// Takes `branch` from a bundle made in the workspace: UNTRUSTED data, checked object by object.
    /// The commits it starts from are fetched from the remote first.
    pub async fn import(&self, bundle: &Path, branch: &str) -> Result<(), String> {
        for (i, sha) in prerequisites(bundle)?.iter().enumerate() {
            let spec = format!("+{sha}:refs/neo/base{i}");
            self.git(
                &[
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--depth=1",
                    &self.url,
                    &spec,
                ],
                &[],
            )
            .await
            .map_err(|e| {
                format!(
                    "the commit this work starts from is not on {} ({e})",
                    self.name
                )
            })?;
        }
        let path = bundle.to_string_lossy();
        let spec = format!("+refs/heads/{branch}:refs/heads/{branch}");
        self.git(
            &["fetch", "--quiet", "--no-tags", &path, &spec],
            &[("transfer.fsckObjects", "true")],
        )
        .await
        .map(drop)
    }

    /// The file of a commit about to be pushed that holds one of these values, if any. A file that held it
    /// on the remote already does not count.
    pub async fn holding(
        &self,
        branch: &str,
        values: &[(String, String)],
    ) -> Result<Option<String>, String> {
        // `git grep` reads one pattern per line: the longest line of a value is enough to know it.
        let lines: Vec<&str> = values
            .iter()
            .filter_map(|(_, v)| v.lines().max_by_key(|l| l.len()))
            .filter(|l| l.len() >= 8)
            .collect();
        if lines.is_empty() {
            return Ok(None);
        }
        let lost = |_| "the commits could not be checked".to_owned();
        let file = self.dir.join("values");
        tokio::fs::write(&file, lines.join("\n") + "\n")
            .await
            .map_err(lost)?;
        let found = self.grep(branch, &file.to_string_lossy()).await;
        let _ = tokio::fs::remove_file(&file).await;
        found
    }

    async fn grep(&self, branch: &str, patterns: &str) -> Result<Option<String>, String> {
        let tip = format!("refs/heads/{branch}");
        let new = [
            "rev-list",
            "--max-count=500",
            &tip,
            "--not",
            "--glob=refs/neo/*",
        ];
        let new = self.git(&new, &[]).await?;
        let old = ["for-each-ref", "--format=%(objectname)", "refs/neo"];
        let old = self.git(&old, &[]).await?;
        // `<commit>:<path>` for each file that holds a value.
        let files = |commits: String| async move {
            let commits: Vec<&str> = commits.split_whitespace().collect();
            let mut out = Vec::new();
            for some in commits.chunks(100) {
                let mut args = vec!["grep", "--fixed-strings", "--files-with-matches", "-a"];
                args.extend(["-f", patterns]);
                args.extend(some);
                match self.git(&args, &[]).await {
                    Ok(o) => out.extend(
                        o.lines()
                            .filter_map(|l| Some(l.split_once(':')?.1.to_owned())),
                    ),
                    // Nothing found: git ends with 1 and says nothing.
                    Err(e) if e.is_empty() => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(out)
        };
        let known = files(old).await?;
        Ok(files(new).await?.into_iter().find(|p| !known.contains(p)))
    }

    /// Pushes `branch`. `expected`: replace the remote branch, only if it is still at that commit.
    pub async fn push(&self, branch: &str, expected: Option<&str>) -> Result<(), String> {
        let spec = format!("refs/heads/{branch}:refs/heads/{branch}");
        let lease = format!(
            "--force-with-lease=refs/heads/{branch}:{}",
            expected.unwrap_or("")
        );
        let mut args = vec!["push", "--quiet", "--no-verify"];
        if expected.is_some() {
            args.push(&lease);
        }
        args.push(&self.url);
        args.push(&spec);
        self.git(&args, &[]).await.map(drop).map_err(|e| {
            if e.contains("fetch first")
                || e.contains("non-fast-forward")
                || e.contains("stale info")
            {
                format!(
                    "{} refused: the branch has commits this session does not have. Fetch them, \
                     merge or rebase, then push again",
                    self.name
                )
            } else {
                e
            }
        })
    }

    /// The files of the repository, in named parts, for [`super::workspace`] to send. The last one,
    /// [`UNPACK`], is the shell script that puts them together: `. unpack` with `$from`, the folder of the
    /// parts, and `$to`, the folder to make. A failure closes the channel before it.
    ///
    /// Not a tar: the `tar` of some systems (Ubuntu 26.04) unpacks with `openat2` only, which the unit of the
    /// tool daemon refuses (`RestrictSUIDSGID=`).
    pub async fn parts(&self) -> mpsc::Receiver<(String, Vec<u8>)> {
        // One file instead of one per branch. Not needed for the copy to be right.
        let _ = self.git(&["pack-refs", "--all"], &[]).await;
        let (tx, rx) = mpsc::channel(1);
        let dir = self.dir.clone();
        tokio::task::spawn_blocking(move || {
            let mut script = String::from("set -e\nmkdir -p \"$to\"\n");
            if send_folder(&dir, "", &mut 0, &mut script, &tx).is_ok() {
                let _ = tx.blocking_send((UNPACK.into(), script.into_bytes()));
            }
        });
        rx
    }
}

/// Name of the last part of [`Scratch::parts`].
pub const UNPACK: &str = "unpack";

fn send_folder(
    dir: &Path,
    inside: &str,
    n: &mut usize,
    script: &mut String,
    tx: &mpsc::Sender<(String, Vec<u8>)>,
) -> std::io::Result<()> {
    use std::fmt::Write;
    use std::io::{Error, ErrorKind, Read};

    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| Error::from(ErrorKind::InvalidData))?;
        let path = format!("{inside}{name}");
        let to = quote(&path);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            let _ = writeln!(script, "mkdir -p \"$to\"/{to}");
            send_folder(&entry.path(), &format!("{path}/"), n, script, tx)?;
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        *n += 1;
        let mut file = std::fs::File::open(entry.path())?;
        let mut parts = 0;
        loop {
            let mut part = Vec::new();
            file.by_ref().take(PART as u64).read_to_end(&mut part)?;
            if part.is_empty() {
                break;
            }
            let part_name = format!("{n}.{parts:06}");
            tx.blocking_send((part_name, part))
                .map_err(|_| Error::from(ErrorKind::BrokenPipe))?;
            parts += 1;
        }
        let _ = match parts {
            0 => writeln!(script, ": > \"$to\"/{to}"),
            1 => writeln!(script, "mv -f \"$from\"/{n}.000000 \"$to\"/{to}"),
            _ => writeln!(
                script,
                "cat \"$from\"/{n}.* > \"$to\"/{to}\nrm -f \"$from\"/{n}.*"
            ),
        };
    }
    Ok(())
}

struct Group(Option<u32>);

impl Drop for Group {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0.and_then(|p| i32::try_from(p).ok()) {
            // SAFETY: the process group we created for this `git`.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
}

async fn capped(r: Option<&mut (impl AsyncReadExt + Unpin)>) -> String {
    let Some(r) = r else { return String::new() };
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    while let Ok(n) = r.read(&mut buf).await {
        if n == 0 {
            break;
        }
        let room = OUTPUT_MAX.saturating_sub(out.len());
        out.extend_from_slice(&buf[..n.min(room)]);
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The commits a bundle builds on (`-<sha>` lines of its header).
fn prerequisites(bundle: &Path) -> Result<Vec<String>, String> {
    use std::io::{BufRead, Read};
    let f = std::fs::File::open(bundle).map_err(|_| "the work could not be read".to_owned())?;
    let mut r = std::io::BufReader::new(f.take(1024 * 1024));
    let mut out = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = r.read_until(b'\n', &mut line).unwrap_or(0);
        if n <= 1 {
            return Ok(out);
        }
        let Some(rest) = line.strip_prefix(b"-") else {
            continue;
        };
        let sha: String = rest
            .iter()
            .take_while(|b| b.is_ascii_hexdigit())
            .map(|b| *b as char)
            .collect();
        if !matches!(sha.len(), 40 | 64) || out.len() >= 64 {
            return Err("the work could not be read".into());
        }
        out.push(sha);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_parts_make_the_same_repository_without_tar() {
        let base = tempfile::tempdir().unwrap();
        let s = Scratch {
            dir: base.path().join("bare"),
            url: String::new(),
            auth: String::new(),
            secret: String::new(),
            name: "GitHub",
            timeout: Duration::from_secs(20),
        };
        std::fs::create_dir(&s.dir).unwrap();
        s.git(&["init", "--quiet", "--bare", "--template=", "."], &[])
            .await
            .unwrap();
        let big: Vec<u8> = (0..PART * 2 + 5).map(|i| (i % 251) as u8).collect();
        std::fs::write(s.dir.join("objects/big"), &big).unwrap();
        std::fs::write(s.dir.join("objects/it's small"), "x").unwrap();
        std::fs::write(s.dir.join("objects/empty"), "").unwrap();

        let from = base.path().join("in");
        std::fs::create_dir(&from).unwrap();
        let mut rx = s.parts().await;
        let mut last = String::new();
        while let Some((name, part)) = rx.recv().await {
            assert!(part.len() <= PART);
            std::fs::write(from.join(&name), part).unwrap();
            last = name;
        }
        assert_eq!(last, UNPACK);

        // Only what every system has: these commands, in a folder of their own.
        let bin = base.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        for tool in ["mkdir", "mv", "cat", "rm"] {
            let found = ["/usr/bin", "/bin"]
                .map(|d| Path::new(d).join(tool))
                .into_iter()
                .find(|p| p.exists())
                .unwrap();
            std::os::unix::fs::symlink(found, bin.join(tool)).unwrap();
        }
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", "from=in to=out/.git\n. ./in/unpack\n"])
            .current_dir(base.path())
            .env_clear()
            .env("PATH", &bin)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let to = base.path().join("out/.git");
        assert_eq!(std::fs::read(to.join("objects/big")).unwrap(), big);
        assert_eq!(std::fs::read(to.join("objects/it's small")).unwrap(), b"x");
        assert_eq!(std::fs::read(to.join("objects/empty")).unwrap(), b"");
        assert!(to.join("refs").is_dir());
        assert_eq!(
            std::fs::read(to.join("HEAD")).unwrap(),
            std::fs::read(s.dir.join("HEAD")).unwrap()
        );
        assert_eq!(std::fs::read_dir(&from).unwrap().count(), 1);
    }
}
