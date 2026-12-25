//! The number of a display. Xvfb finds a free one by the sockets of its network, and each desktop has a network of
//! its own: two would take the same, and the second would replace the socket of the first. The number is taken
//! here, with the lock file every X server respects.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

const FIRST: u32 = 90;
const LAST: u32 = 590;

/// A number no other display has, given back when dropped.
pub struct Number(pub u32);

fn lock_file(n: u32) -> PathBuf {
    format!("/tmp/.X{n}-lock").into()
}

pub fn socket(n: u32) -> PathBuf {
    format!("/tmp/.X11-unix/X{n}").into()
}

/// Whether the lock of `n` was left by a process that is gone (a daemon that was killed).
fn abandoned(n: u32) -> bool {
    std::fs::read_to_string(lock_file(n))
        .ok()
        .and_then(|t| t.trim().parse::<u32>().ok())
        .is_some_and(|pid| !PathBuf::from(format!("/proc/{pid}")).exists())
}

impl Number {
    pub fn take() -> Result<Number, String> {
        for n in FIRST..LAST {
            let locked = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o444)
                .open(lock_file(n));
            match locked {
                Ok(mut f) => {
                    let taken = Number(n);
                    f.write_all(format!("{:>10}\n", std::process::id()).as_bytes())
                        .map_err(|e| format!("cannot take a display number: {e}"))?;
                    // One that listens without a lock.
                    if std::os::unix::net::UnixStream::connect(socket(n)).is_ok() {
                        std::mem::forget(taken);
                        let _ = std::fs::remove_file(lock_file(n));
                        continue;
                    }
                    return Ok(taken);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if abandoned(n) {
                        // For the next desktop: taking it now could take it from another daemon that does the same.
                        let _ = std::fs::remove_file(lock_file(n));
                    }
                }
                Err(e) => return Err(format!("cannot take a display number in /tmp: {e}")),
            }
        }
        Err("no display number is free".into())
    }
}

impl Drop for Number {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(socket(self.0));
        let _ = std::fs::remove_file(lock_file(self.0));
    }
}
