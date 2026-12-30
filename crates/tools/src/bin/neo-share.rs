//! `neo-share`: lends a folder of `~/neo-share` to an agent, under your own account (`neo_tools::share`).
//!
//!   neo-share list
//!   neo-share grant FOLDER AGENT [--ro]
//!   neo-share revoke FOLDER AGENT
//!   neo-share lock
//!   neo-share serve --allow-user neo            one request on stdin (`neo-share.socket`, `Accept=yes`)
//!   neo-share serve --listen SOCKET             the same on a socket of its own (development)
//!
//! `--root FOLDER` before the command replaces `~/neo-share`.

#[cfg(target_os = "linux")]
fn main() {
    if let Err(e) = run(std::env::args().skip(1).collect()) {
        eprintln!("neo-share: {e}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "linux")]
fn run(mut args: Vec<String>) -> Result<(), String> {
    use std::path::PathBuf;

    use neo_tools::share::{default_root, Access, Share};

    let root = if args.first().is_some_and(|a| a == "--root") && args.len() > 1 {
        args.remove(0);
        PathBuf::from(args.remove(0))
    } else {
        let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
        default_root(&PathBuf::from(home))
    };
    let share = Share {
        root,
        passwd: PathBuf::from("/etc/passwd"),
    };
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["list"] => {
            for (folder, agents) in share.list()? {
                let who: Vec<String> = agents
                    .iter()
                    .map(|(a, x)| format!("{a} ({})", x.as_str()))
                    .collect();
                let who = if who.is_empty() {
                    "no agent".to_owned()
                } else {
                    who.join(", ")
                };
                println!("{folder}: {who}");
            }
            Ok(())
        }
        ["grant", folder, agent] => share.set(folder, agent, Access::Rw),
        ["grant", folder, agent, "--ro"] => share.set(folder, agent, Access::Ro),
        ["revoke", folder, agent] => share.set(folder, agent, Access::None),
        ["lock"] => share.lock(),
        ["serve", "--allow-user", user] => serve::connection(&share, user),
        ["serve", "--listen", path] => serve::listen(&share, path),
        _ => Err(
            "usage: neo-share list | grant FOLDER AGENT [--ro] | revoke FOLDER AGENT | lock".into(),
        ),
    }
}

#[cfg(target_os = "linux")]
mod serve {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::fd::{AsFd, FromRawFd};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::Duration;

    use neo_tools::provision::uid_of;
    use neo_tools::share::{Share, MAX_REQUEST_BYTES};

    fn answer(share: &Share, sock: &UnixStream) -> Result<(), String> {
        sock.set_read_timeout(Some(Duration::from_secs(5)))
            .map_err(|e| e.to_string())?;
        let mut line = Vec::new();
        BufReader::new(sock.take(MAX_REQUEST_BYTES as u64 + 1))
            .read_until(b'\n', &mut line)
            .map_err(|e| e.to_string())?;
        let reply = share.handle(line.trim_ascii_end());
        let mut out = sock;
        writeln!(out, "{reply}").map_err(|e| e.to_string())
    }

    fn peer(sock: &UnixStream) -> Result<u32, String> {
        rustix::net::sockopt::socket_peercred(sock.as_fd())
            .map(|c| c.uid.as_raw())
            .map_err(|e| e.to_string())
    }

    /// The connection given by systemd on descriptor 0, from the server's account only.
    pub fn connection(share: &Share, user: &str) -> Result<(), String> {
        // SAFETY: systemd passes an open socket as descriptor 0; it is taken once and only here.
        let sock = unsafe { UnixStream::from_raw_fd(0) };
        let passwd = std::fs::read_to_string(&share.passwd).map_err(|e| e.to_string())?;
        let want = uid_of(&passwd, user).ok_or("the allowed user is unknown")?;
        if peer(&sock)? != want {
            return Err("peer refused".into());
        }
        answer(share, &sock)
    }

    /// A socket of our own, for a development setup where the server runs under the same account.
    pub fn listen(share: &Share, path: &str) -> Result<(), String> {
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path).map_err(|e| e.to_string())?;
        let me = rustix::process::geteuid().as_raw();
        for sock in listener.incoming() {
            let sock = sock.map_err(|e| e.to_string())?;
            if peer(&sock)? != me {
                continue;
            }
            if let Err(e) = answer(share, &sock) {
                eprintln!("neo-share: {e}");
            }
        }
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("neo-share: Linux only");
    std::process::exit(2);
}
