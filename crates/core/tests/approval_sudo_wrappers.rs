//! `sudo -S` derrière un enveloppeur, `-lS`, un corps de `case` (upstream v0.23.6 : famille « sudo stdin guard »).

use neo_core::approval::floor::{clean_text, hardline};
use neo_core::approval::shell::parse;

fn blocked(c: &str) -> bool {
    hardline(&parse(&clean_text(c))).is_some()
}

#[test]
fn sudo_stdin_is_blocked_behind_wrappers() {
    for c in [
        "sudo -S true",
        "sudo -lS",
        "sudo --stdin id",
        "env sudo -S id",
        "env FOO=1 sudo -S id",
        "nice -n 5 sudo -S id",
        "nohup sudo -S id",
        "timeout 5 sudo -S id",
        "command sudo -S id",
        "exec sudo -S id",
        "time sudo -S id",
        "stdbuf -o0 sudo -S id",
        "xargs sudo -S id",
        "echo x | sudo -S id",
        "case x in x) sudo -S id;; esac",
        "if true; then sudo -S id; fi",
        "bash -c 'sudo -S id'",
        "sh -c \"env sudo -S id\"",
        "sudo -u root -S id",
    ] {
        assert!(blocked(c), "not blocked: {c}");
    }
}

#[test]
fn sudo_without_stdin_is_not_floored() {
    for c in [
        "sudo -n true",
        "sudo -u root ls",
        "env sudo -l",
        "echo sudo -S",
    ] {
        assert!(!blocked(c), "wrongly blocked: {c}");
    }
}
