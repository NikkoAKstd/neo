//! Politique des commandes à identifiants : noms, variables, arguments, expurgation.

use neo_core::cli::*;

fn v(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

#[test]
fn plain_program_names_are_accepted() {
    for ok in [
        "gh", "git", "glab", "aws", "kubectl", "my-tool", "tool_2", "x.y", "g++",
    ] {
        assert_eq!(check_program(ok), Ok(()), "{ok}");
    }
}

#[test]
fn paths_and_odd_names_are_refused() {
    for bad in [
        "",
        "/usr/bin/gh",
        "../gh",
        "a/b",
        "-gh",
        ".gh",
        "gh x",
        "gh;ls",
        "gh\n",
        &"a".repeat(65),
    ] {
        assert!(check_program(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn shells_interpreters_and_env_dumpers_are_forbidden() {
    for bad in [
        "sh",
        "bash",
        "env",
        "printenv",
        "python",
        "python3",
        "python3.12",
        "perl",
        "perl5",
        "node",
        "xargs",
        "timeout",
        "sudo",
        "cat",
        "awk",
        "sed",
        "busybox",
        "nohup",
    ] {
        let e = check_program(bad).unwrap_err();
        assert!(e.contains("cannot hold credentials"), "{bad}: {e}");
    }
}

#[test]
fn env_names() {
    for ok in ["GH_TOKEN", "GITHUB_TOKEN", "_X", "A1_B2"] {
        assert_eq!(check_env_name(ok), Ok(()), "{ok}");
    }
    for bad in [
        "",
        "gh_token",
        "1A",
        "A-B",
        "A B",
        "PATH",
        "HOME",
        "LANG",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        &"A".repeat(65),
    ] {
        assert!(check_env_name(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn argument_prefixes_are_matched_word_by_word() {
    let allow = vec![v(&["pr"]), v(&["issue", "list"]), v(&["repo", "view"])];
    for ok in [
        &["pr"][..],
        &["pr", "list"],
        &["pr", "create", "--title", "x"],
        &["issue", "list", "-L", "5"],
    ] {
        assert!(args_allowed(&allow, &v(ok)), "{ok:?}");
    }
    for bad in [
        &[][..],
        &["issue"],
        &["issue", "create"],
        &["api", "/user"],
        &["--version"],
        &["-R", "x/y", "pr", "list"], // un drapeau avant la sous-commande ne passe pas
        &["pro"],                     // pas de préfixe de mot
        &["PR"],
    ] {
        assert!(!args_allowed(&allow, &v(bad)), "{bad:?}");
    }
}

#[test]
fn empty_allow_list_allows_nothing() {
    assert!(!args_allowed(&[], &v(&["pr"])));
    assert!(!args_allowed(&[vec![]], &v(&["pr"])));
    assert!(!args_allowed(&[vec![]], &[]));
}

#[test]
fn args_are_bounded() {
    assert!(check_args(&v(&["a", "b"])).is_ok());
    assert!(check_args(&vec!["x".to_string(); MAX_ARGS]).is_ok());
    assert!(check_args(&vec!["x".to_string(); MAX_ARGS + 1]).is_err());
    assert!(check_args(&["a".repeat(MAX_ARG_BYTES + 1)]).is_err());
    assert!(check_args(&v(&["a\0b"])).is_err());
}

#[test]
fn redact_replaces_every_occurrence() {
    let secrets = v(&["ghp_secretvalue123"]);
    assert_eq!(
        redact("token=ghp_secretvalue123 and ghp_secretvalue123!", &secrets),
        "token=[REDACTED] and [REDACTED]!"
    );
    assert_eq!(redact("nothing here", &secrets), "nothing here");
}

#[test]
fn redact_handles_overlapping_secrets_longest_first() {
    let secrets = v(&["abcdef", "abcdefghij"]);
    assert_eq!(redact("x abcdefghij y", &secrets), "x [REDACTED] y");
    assert_eq!(redact("abcdef", &secrets), "[REDACTED]");
}

#[test]
fn redact_ignores_short_values() {
    // une valeur de 3 caractères abîmerait tout texte
    assert_eq!(
        redact("true false 1", &v(&["true", "1", ""])),
        "true false 1"
    );
    assert_eq!(redact("abcde", &v(&["abcde"])), "abcde"); // 5 < 6
    assert_eq!(redact("abcdef", &v(&["abcdef"])), "[REDACTED]");
}

#[test]
fn redact_is_a_noop_without_secrets() {
    assert_eq!(redact("anything", &[]), "anything");
}

// --- mots refusés ---------------------------------------------------------

#[test]
fn denied_words_are_found_in_arguments_and_their_segments() {
    let deny = v(&["main", "master", "--force", "-f"]);
    for hit in [
        &["push", "origin", "main"][..],
        &["push", "origin", "HEAD:main"],
        &["push", "origin", "refs/heads/main"],
        &["push", "origin", "+main"],
        &["push", "origin", "feature:master"],
        &["push", "--force", "origin", "x"],
        &["push", "--force=true"],
        &["push", "-f"],
        &["pr", "merge", "-f"],
    ] {
        assert!(args_denied(&deny, &v(hit)).is_some(), "{hit:?}");
    }
}

#[test]
fn ordinary_arguments_are_not_denied() {
    let deny = v(&["main", "--force"]);
    for ok in [
        &["push", "origin", "claude/auto-improve"][..],
        &["push", "origin", "HEAD"],
        &["pr", "create", "--title", "mainly harmless"],
        &["push", "--force-with-lease"], // un autre drapeau : liste à compléter si on veut le refuser
        &["push", "origin", "feature/maintenance"],
        &["status"],
    ] {
        assert_eq!(args_denied(&deny, &v(ok)), None, "{ok:?}");
    }
}

#[test]
fn denial_reports_the_matching_word() {
    let deny = v(&["main", "--admin"]);
    assert_eq!(args_denied(&deny, &v(&["x", "--admin"])), Some("--admin"));
    assert_eq!(args_denied(&deny, &v(&["main", "--admin"])), Some("main"));
}

#[test]
fn empty_deny_list_or_empty_word_denies_nothing() {
    assert_eq!(args_denied(&[], &v(&["main"])), None);
    assert_eq!(args_denied(&v(&[""]), &v(&["", "a"])), None);
}

#[test]
fn deny_write_spares_the_read_prefixes_only() {
    let w = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
    let deny = vec!["--force".to_string()];
    let deny_write = vec!["main".to_string()];
    let read = vec![w("fetch"), w("pull --ff-only")];
    let d = |s: &str| args_denied_for(&deny, &deny_write, &read, &w(s));
    assert_eq!(d("fetch origin main"), None);
    assert_eq!(d("pull --ff-only origin main"), None);
    assert_eq!(d("push origin main"), Some("main"));
    assert_eq!(d("push origin HEAD:main"), Some("main"));
    assert_eq!(d("pull origin main"), Some("main"));
    // `deny` s'applique toujours, lecture comprise
    assert_eq!(d("fetch --force origin main"), Some("--force"));
}
