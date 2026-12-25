//! systemd socket activation (`deploy/neo-tools.socket`), implemented by
//! hand (the `sd_listen_fds` protocol, no extra dependency).
//!
//! systemd creates `/run/neo/tools.sock` itself, owned by the
//! server's user with mode 0600 (`SocketUser=neo`, `SocketMode=0600`), and
//! passes the listening socket to the daemon as descriptor 3, with
//! `LISTEN_PID` set to the daemon's pid and `LISTEN_FDS=1`. The daemon never
//! owns the socket file: only the server's uid can connect to it, not the
//! commands the daemon runs (they share the daemon's uid).
//!
//! The descriptor arrives without `FD_CLOEXEC`; it is set at once so that it
//! cannot reach a child (the shell path also closes everything above 2).

/// First descriptor systemd passes (`SD_LISTEN_FDS_START`).
pub const LISTEN_FDS_START: i32 = 3;

/// How many sockets systemd passed to this process, from the values of
/// `LISTEN_PID` and `LISTEN_FDS`: 0 when `LISTEN_PID` is absent or names
/// another process (variables inherited from an activated parent), 1 when the
/// one expected socket is there. Anything else is an error: a malformed value
/// or a socket count other than one.
pub fn passed_fds(
    listen_pid: Option<&str>,
    listen_fds: Option<&str>,
    own_pid: u32,
) -> Result<usize, String> {
    let Some(pid) = listen_pid else {
        return Ok(0);
    };
    let pid: u32 = pid
        .trim()
        .parse()
        .map_err(|_| "LISTEN_PID is not a process id".to_string())?;
    if pid != own_pid {
        return Ok(0);
    }
    let n: usize = listen_fds
        .ok_or("LISTEN_PID names this process but LISTEN_FDS is missing")?
        .trim()
        .parse()
        .map_err(|_| "LISTEN_FDS is not a number".to_string())?;
    if n != 1 {
        return Err(format!(
            "expected exactly one socket from systemd (LISTEN_FDS=1), got {n}"
        ));
    }
    Ok(1)
}

/// Checks that `fd` is a listening unix stream socket, marks it close-on-exec
/// and returns it as a non-blocking listener.
#[cfg(target_os = "linux")]
pub fn listener_from_fd(
    fd: std::os::fd::OwnedFd,
) -> Result<std::os::unix::net::UnixListener, String> {
    use std::os::fd::AsRawFd;

    let st =
        rustix::fs::fstat(&fd).map_err(|e| format!("cannot inspect the passed socket: {e}"))?;
    if rustix::fs::FileType::from_raw_mode(st.st_mode) != rustix::fs::FileType::Socket {
        return Err("the passed descriptor is not a socket".to_string());
    }
    let opt = |name: libc::c_int| -> Result<libc::c_int, String> {
        let mut v: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: `v` and `len` are valid for writes of a c_int.
        let r = unsafe {
            libc::getsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                name,
                (&mut v as *mut libc::c_int).cast(),
                &mut len,
            )
        };
        if r != 0 {
            return Err(format!(
                "cannot inspect the passed socket: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(v)
    };
    if opt(libc::SO_DOMAIN)? != libc::AF_UNIX {
        return Err("the passed socket is not a unix socket".to_string());
    }
    if opt(libc::SO_TYPE)? != libc::SOCK_STREAM {
        return Err("the passed socket is not a stream socket".to_string());
    }
    if opt(libc::SO_ACCEPTCONN)? == 0 {
        return Err("the passed socket is not listening".to_string());
    }
    rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::CLOEXEC)
        .map_err(|e| format!("cannot mark the passed socket close-on-exec: {e}"))?;
    let listener = std::os::unix::net::UnixListener::from(fd);
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("cannot make the passed socket non-blocking: {e}"))?;
    Ok(listener)
}

/// The socket systemd passed to this process, if any (see [`passed_fds`]).
/// Call it once: the descriptor is taken over.
#[cfg(target_os = "linux")]
pub fn take_listener() -> Result<Option<std::os::unix::net::UnixListener>, String> {
    use std::os::fd::{FromRawFd, OwnedFd};

    let pid = std::env::var("LISTEN_PID").ok();
    let fds = std::env::var("LISTEN_FDS").ok();
    if passed_fds(pid.as_deref(), fds.as_deref(), std::process::id())? == 0 {
        return Ok(None);
    }
    // SAFETY: LISTEN_PID/LISTEN_FDS (checked by `passed_fds`) say that
    // systemd passed descriptor 3 to THIS process, so by the protocol 3 was
    // already open when the process was exec'd: no later open in the daemon (runtime, cgroup setup, workspace
    // root, all of which run before this call) can have been given number 3,
    // and nothing else wraps it. Taking it over once is therefore sound; it
    // is validated as a listening AF_UNIX socket before use.
    let fd = unsafe { OwnedFd::from_raw_fd(LISTEN_FDS_START) };
    listener_from_fd(fd).map(Some)
}

/// No socket activation outside Linux (the daemon only runs there).
#[cfg(not(target_os = "linux"))]
pub fn take_listener() -> Result<Option<std::os::unix::net::UnixListener>, String> {
    Ok(None)
}
