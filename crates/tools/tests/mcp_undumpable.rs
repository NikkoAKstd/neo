//! `make_undumpable` (called first by `run_mcp`). In a binary of its own: it
//! changes the test process itself. Linux only.
#![cfg(target_os = "linux")]

#[test]
fn the_mcp_daemon_becomes_non_dumpable() {
    // SAFETY: plain system calls.
    assert_eq!(unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) }, 1);
    neo_tools::daemon::mcp::make_undumpable().unwrap();
    assert_eq!(unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) }, 0);
}
