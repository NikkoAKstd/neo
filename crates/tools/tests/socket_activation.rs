//! systemd socket activation (`neo-tools.socket`): the daemon serves on
//! the listening socket systemd passes as descriptor 3 (`LISTEN_PID`,
//! `LISTEN_FDS`), and only binds `--socket` itself without one.

use neo_tools::daemon::activation::passed_fds;

#[test]
fn no_variables_means_no_passed_socket() {
    assert_eq!(passed_fds(None, None, 42), Ok(0));
    assert_eq!(passed_fds(None, Some("1"), 42), Ok(0));
}

#[test]
fn variables_meant_for_another_process_are_ignored() {
    // Inherited from a parent that was activated: not ours.
    assert_eq!(passed_fds(Some("41"), Some("1"), 42), Ok(0));
}

#[test]
fn one_socket_for_this_process_is_taken() {
    assert_eq!(passed_fds(Some("42"), Some("1"), 42), Ok(1));
}

#[test]
fn malformed_or_unexpected_values_are_refused() {
    assert!(passed_fds(Some("x"), Some("1"), 42).is_err());
    assert!(passed_fds(Some("42"), None, 42).is_err());
    assert!(passed_fds(Some("42"), Some("one"), 42).is_err());
    assert!(passed_fds(Some("42"), Some("0"), 42).is_err());
    // neo-tools.socket declares exactly one socket.
    assert!(passed_fds(Some("42"), Some("2"), 42).is_err());
}

#[cfg(target_os = "linux")]
mod linux {
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use neo_core::{Tool, ToolCtx};
    use neo_tools::client::{ClientCaps, ToolClient};
    use neo_tools::daemon::activation::listener_from_fd;
    use neo_tools::proxy::ProxyTool;
    use serde_json::json;
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    fn cloexec(fd: &OwnedFd) -> bool {
        rustix::io::fcntl_getfd(fd)
            .unwrap()
            .contains(rustix::io::FdFlags::CLOEXEC)
    }

    #[test]
    fn a_listening_unix_stream_socket_is_accepted_and_made_cloexec() {
        let tmp = tempfile::tempdir().unwrap();
        let l = std::os::unix::net::UnixListener::bind(tmp.path().join("s")).unwrap();
        let fd = OwnedFd::from(l);
        // systemd passes the descriptor without FD_CLOEXEC.
        rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::empty()).unwrap();
        assert!(!cloexec(&fd));
        let l = listener_from_fd(fd).expect("a listening unix socket");
        let fd = OwnedFd::from(l);
        assert!(cloexec(&fd), "the passed socket would leak into children");
    }

    #[test]
    fn anything_but_a_listening_unix_stream_socket_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        // A regular file.
        let f = std::fs::File::create(tmp.path().join("f")).unwrap();
        assert!(listener_from_fd(OwnedFd::from(f)).is_err());
        // A datagram socket.
        let d = std::os::unix::net::UnixDatagram::bind(tmp.path().join("d")).unwrap();
        assert!(listener_from_fd(OwnedFd::from(d)).is_err());
        // A connected (not listening) stream socket.
        let (a, _b) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(listener_from_fd(OwnedFd::from(a)).is_err());
        // A TCP listener.
        let t = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(listener_from_fd(OwnedFd::from(t)).is_err());
    }

    /// The real binary, started the way systemd starts it: the listening
    /// socket as descriptor 3, `LISTEN_PID` naming the daemon's own pid
    /// (`exec` keeps the pid of the `sh` that sets it). The daemon must serve
    /// on it and never bind `--socket`.
    #[tokio::test]
    async fn the_daemon_serves_on_the_socket_systemd_passes() {
        let tmp = tempfile::tempdir().unwrap();
        // The daemon refuses root: in the (root) test container it runs as
        // nobody, which must reach the directory.
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
        let activated = tmp.path().join("activated.sock");
        let listener = std::os::unix::net::UnixListener::bind(&activated).unwrap();
        std::fs::set_permissions(&activated, std::fs::Permissions::from_mode(0o777)).unwrap();
        let fd = OwnedFd::from(listener);
        let raw = fd.as_raw_fd();
        let fallback = tmp.path().join("fallback.sock");
        let workspaces = tmp.path().join("ws");

        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(r#"LISTEN_PID=$$ LISTEN_FDS=1 exec "$0" --socket "$1" --workspaces "$2""#)
            .arg(env!("CARGO_BIN_EXE_neo-toolrunner"))
            .arg(&fallback)
            .arg(&workspaces)
            .current_dir(tmp.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        let root = rustix::process::geteuid().is_root();
        // SAFETY: only async-signal-safe system calls between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if raw != 3 {
                    if libc::dup2(raw, 3) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                } else if libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if root && (libc::setgid(65534) != 0 || libc::setuid(65534) != 0) {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().unwrap();
        drop(fd);

        let client = Arc::new(ToolClient::connect(&activated, ClientCaps::default()));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !client.is_available() {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("the daemon exited: {status}");
            }
            assert!(Instant::now() < deadline, "daemon not reachable on fd 3");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let (tx, _rx) = mpsc::channel(8);
        let ctx = ToolCtx {
            session_id: "s1".into(),
            call_id: "c1".into(),
            cancel: CancellationToken::new(),
            progress: tx,
            host: None,
        };
        let out = ProxyTool::new(client.clone(), "write_file")
            .unwrap()
            .call(ctx, json!({"path": "a.txt", "content": "via fd 3"}))
            .await
            .expect("write_file through the activated socket");
        assert!(out.content.contains("bytes"), "{}", out.content);
        assert_eq!(
            std::fs::read_to_string(workspaces.join("s1/a.txt")).unwrap(),
            "via fd 3"
        );
        assert!(
            !fallback.exists(),
            "an activated daemon must not bind --socket"
        );
        // `SIGTERM` is handled, not left to the kernel: the first process of a container would otherwise ignore it.
        // SAFETY: plain system call on our own child.
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
        let deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(s) = child.try_wait().unwrap() {
                break s;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                panic!("the daemon ignored SIGTERM");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(status.code(), Some(0), "{status}");
    }
}
