//! Port de `TestSanitizePluginName`, `TestResolveGitUrl`, `TestResolveSubdirWithin`, `TestRepoNameFromUrl`
//! (`test_plugins_cmd.py`) et des cas d'identifiants d'URL de `test_plugin_install_ref.py`.

use std::fs;

use neo_plugins::{
    canonical_source, insecure_scheme, normalize_exact_revision, repo_name_from_url,
    resolve_git_url, resolve_subdir_within, sanitize_plugin_name, scrub_git_url, FailureClass,
};

fn url(id: &str) -> (String, Option<String>) {
    resolve_git_url(id).unwrap()
}

#[test]
fn shorthand_resolves_to_github_with_an_optional_subdirectory() {
    assert_eq!(
        url("owner/repo"),
        ("https://github.com/owner/repo.git".into(), None)
    );
    assert_eq!(
        url("owner/repo/path/to/plugin"),
        (
            "https://github.com/owner/repo.git".into(),
            Some("path/to/plugin".into())
        )
    );
    assert_eq!(
        url("owner/repo#sub/dir"),
        (
            "https://github.com/owner/repo.git".into(),
            Some("sub/dir".into())
        )
    );
    assert_eq!(
        url("/owner/repo/"),
        ("https://github.com/owner/repo.git".into(), None)
    );
    assert_eq!(
        url("owner/repo/a#b"),
        (
            "https://github.com/owner/repo.git".into(),
            Some("a/b".into())
        )
    );
}

#[test]
fn invalid_shorthand_is_refused_with_the_expected_forms() {
    for bad in ["justaname", "", "/", "owner"] {
        let e = resolve_git_url(bad).unwrap_err();
        assert!(
            e.contains("Invalid plugin identifier") && e.contains("owner/repo"),
            "{bad}: {e}"
        );
    }
}

#[test]
fn urls_with_a_fragment_or_a_git_boundary_split_the_subdirectory() {
    assert_eq!(
        url("https://github.com/owner/repo.git#my-plugin"),
        (
            "https://github.com/owner/repo.git".into(),
            Some("my-plugin".into())
        )
    );
    assert_eq!(
        url("https://example.com/r.git#/x/"),
        ("https://example.com/r.git".into(), Some("x".into()))
    );
    assert_eq!(
        url("https://example.com/r.git#"),
        ("https://example.com/r.git".into(), None)
    );
    assert_eq!(
        url("https://example.com/r.git/sub/dir/"),
        ("https://example.com/r.git".into(), Some("sub/dir".into()))
    );
    assert_eq!(
        url("file:///tmp/r#p"),
        ("file:///tmp/r".into(), Some("p".into()))
    );
}

#[test]
fn github_browser_urls_are_unwrapped() {
    assert_eq!(
        url("https://github.com/o/r/tree/main/a/b"),
        ("https://github.com/o/r.git".into(), Some("a/b".into()))
    );
    assert_eq!(
        url("https://github.com/o/r.git/tree/main/a?x=1#frag"),
        ("https://github.com/o/r.git".into(), Some("a".into()))
    );
    assert_eq!(
        url("https://github.com/o/r/tree/main"),
        ("https://github.com/o/r.git".into(), None)
    );
    assert_eq!(
        url("https://github.com/o/r/blob/main/x"),
        ("https://github.com/o/r.git".into(), None)
    );
}

#[test]
fn non_browser_urls_pass_through() {
    for id in [
        "https://github.com/owner/repo",
        "https://github.com/owner/repo.git",
        "https://github.com/owner",
        "https://github.com/owner/repo/branches",
        "https://github.com/owner//tree/main",
        "https://gitlab.com/owner/repo/tree/main",
        "git@github.com:owner/repo.git",
        "file:///tmp/repo/tree/main",
    ] {
        assert_eq!(url(id), (id.to_string(), None), "{id}");
    }
}

#[test]
fn hostile_identifiers_are_refused() {
    for bad in [
        "https://exa mple.com/r.git",
        "https://example.com/r.git\n--upload-pack=x",
        "owner/repo\0",
        "ssh://-oProxyCommand=x/r",
        "git@-oProxyCommand=x:repo",
        "ext::sh -c evil",
        "-oProxyCommand=x/y",
        "--upload-pack=evil/repo",
    ] {
        assert!(resolve_git_url(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn insecure_schemes_are_flagged() {
    assert!(insecure_scheme("http://example.com/r.git") && insecure_scheme("file:///tmp/r"));
    assert!(
        !insecure_scheme("https://example.com/r.git")
            && !insecure_scheme("git@github.com:o/r.git")
            && !insecure_scheme("ssh://git@h/r")
    );
}

#[test]
fn canonical_source_never_persists_http_credentials() {
    assert_eq!(
        canonical_source("https://user:token@example.com/owner/repo.git", None),
        "https://example.com/owner/repo.git"
    );
    assert_eq!(
        canonical_source("https://example.com/owner/repo.git?token=secret", None),
        "https://example.com/owner/repo.git"
    );
    assert_eq!(
        canonical_source("https://example.com/o/r.git#frag", Some("sub")),
        "https://example.com/o/r.git#sub"
    );
    assert_eq!(
        scrub_git_url("http://u:p@HOST.example:8080/a/b?q#f"),
        "http://host.example:8080/a/b"
    );
    assert_eq!(scrub_git_url("https://u@[::1]:9/r"), "https://[::1]:9/r");
    // hors http(s) : inchangé (ssh n'embarque pas de secret dans l'URL)
    assert_eq!(
        scrub_git_url("git@github.com:o/r.git"),
        "git@github.com:o/r.git"
    );
    assert_eq!(scrub_git_url("file:///tmp/r"), "file:///tmp/r");
}

#[test]
fn repo_names_come_from_the_last_path_component() {
    assert_eq!(
        repo_name_from_url("https://github.com/owner/my-plugin.git"),
        "my-plugin"
    );
    assert_eq!(
        repo_name_from_url("https://github.com/owner/my-plugin/"),
        "my-plugin"
    );
    assert_eq!(
        repo_name_from_url("git@github.com:owner/my-plugin.git"),
        "my-plugin"
    );
    assert_eq!(
        repo_name_from_url("git@github.com:my-plugin.git"),
        "my-plugin"
    );
}

#[test]
fn only_a_full_commit_sha_is_an_exact_revision() {
    let sha = "0123456789abcdef0123456789abcdef01234567";
    assert_eq!(normalize_exact_revision(sha).unwrap(), sha);
    assert_eq!(normalize_exact_revision(&sha.to_uppercase()).unwrap(), sha);
    for bad in [
        "main",
        "v1.0",
        "0123456",
        &sha[..39],
        &format!("{sha}0"),
        "",
        "g123456789abcdef0123456789abcdef01234567",
        "--upload-pack=x",
    ] {
        assert_eq!(
            normalize_exact_revision(bad).unwrap_err(),
            "--ref must be a full 40-character commit SHA.",
            "{bad}"
        );
    }
}

#[test]
fn sanitize_accepts_a_simple_name_and_rejects_traversal() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    assert_eq!(
        sanitize_plugin_name("my-plugin", &root, false).unwrap(),
        root.join("my-plugin")
    );
    for (bad, needle) in [
        ("", "must not be empty"),
        (".", "must not reference the plugins directory itself"),
        ("..", "must not reference the plugins directory itself"),
        ("../../etc/passwd", "must not contain"),
        ("a/b", "must not contain '/'"),
        ("a\\b", "must not contain '\\'"),
        ("a\0b", "control characters"),
    ] {
        let e = sanitize_plugin_name(bad, &root, false).unwrap_err();
        assert!(e.contains(needle), "{bad:?}: {e}");
    }
}

#[test]
fn sanitize_with_subdirs_allows_category_keys_but_never_escapes() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    assert_eq!(
        sanitize_plugin_name("web/firecrawl", &root, true).unwrap(),
        root.join("web/firecrawl")
    );
    assert_eq!(
        sanitize_plugin_name("/web/firecrawl/", &root, true).unwrap(),
        root.join("web/firecrawl")
    );
    for bad in ["../x", "a/../../x", "a\\b", "/", ""] {
        assert!(sanitize_plugin_name(bad, &root, true).is_err(), "{bad:?}");
    }
}

#[cfg(unix)]
#[test]
fn sanitize_rejects_a_name_whose_target_resolves_outside_through_a_link() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    let plugins = root.join("plugins");
    fs::create_dir_all(&plugins).unwrap();
    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, plugins.join("evil")).unwrap();
    let e = sanitize_plugin_name("evil", &plugins, false).unwrap_err();
    assert!(e.contains("resolves outside the plugins directory"), "{e}");
}

#[test]
fn a_valid_nested_subdir_resolves_and_traversal_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("a/b/c")).unwrap();
    assert_eq!(
        resolve_subdir_within(&root, "a/b/c").unwrap(),
        root.join("a/b/c")
    );
    fs::write(root.join("file"), "").unwrap();
    for (bad, needle) in [
        ("../x", "escapes the repository"),
        ("/etc", "escapes the repository"),
        ("missing", "does not exist"),
        ("file", "is not a directory"),
    ] {
        let e = resolve_subdir_within(&root, bad).unwrap_err();
        assert_eq!(e.class, FailureClass::InvalidSource, "{bad}");
        assert!(e.message.contains(needle), "{bad}: {}", e.message);
    }
}

#[cfg(unix)]
#[test]
fn a_symlink_cannot_carry_the_subdirectory_out_of_the_clone() {
    let t = tempfile::tempdir().unwrap();
    let base = t.path().canonicalize().unwrap();
    let clone = base.join("clone");
    fs::create_dir_all(&clone).unwrap();
    fs::create_dir_all(base.join("outside")).unwrap();
    std::os::unix::fs::symlink(base.join("outside"), clone.join("link")).unwrap();
    let e = resolve_subdir_within(&clone, "link").unwrap_err();
    assert!(
        e.message.contains("escapes the repository"),
        "{}",
        e.message
    );
}
