//! The full path of the session's own folder, as the model reads it in the output of a command (`pwd`, a stack
//! trace) and writes it back: `cd /var/lib/neo-tools/workspaces/p_default && npm test`. A command already starts
//! there, so that `cd` says nothing, but it made another command of it: a rule or an "always" given for `npm test`
//! did not match, and the card hid the command behind a path. The file tools refuse such a path altogether.
//!
//! Only the folder the session works in is recognised, by its key; the path of another one is left as written.

/// Does the daemon keep its workspaces in a folder that ends like this? `--workspaces` of the units and of the
/// containers: `…/workspaces`, or `…/profiles/<profile>` for the daemon of a profile; with agent folders
/// (`install.sh --agent-homes`), `/home/neo` or `/home/neo-p-<profile>`.
fn holds_workspaces(parent: &[&str]) -> bool {
    match parent {
        ["home", agent] => *agent == "neo" || agent.starts_with("neo-p-"),
        _ => matches!(parent, [.., "workspaces"] | [.., "profiles", _]),
    }
}

/// `path` relative to the workspace `key`, when it is an absolute path to it or inside it (`""`: itself).
pub(crate) fn relative<'a>(path: &'a str, key: &str) -> Option<&'a str> {
    let inner = path.strip_prefix('/')?;
    let inner = inner.strip_suffix('/').unwrap_or(inner);
    let parts: Vec<&str> = inner.split('/').collect();
    if key.is_empty() || parts.iter().any(|p| matches!(*p, "" | "." | "..")) {
        return None;
    }
    let at = parts
        .iter()
        .enumerate()
        .position(|(i, p)| *p == key && holds_workspaces(&parts[..i]))?;
    let before: usize = parts[..=at].iter().map(|p| p.len() + 1).sum();
    Some(inner.get(before..).unwrap_or(""))
}

/// `command` without the `cd <own folder> &&` it starts with (`cd sub &&` for a folder inside). `None`: nothing to
/// change. Only the plain form, whose meaning is certain: one literal path, then `&&`.
pub(crate) fn without_cd(command: &str, key: &str) -> Option<String> {
    let after = command.trim_start().strip_prefix("cd")?;
    let arg = after.trim_start_matches([' ', '\t']);
    if arg.len() == after.len() {
        return None;
    }
    let (path, rest) = match arg.chars().next()? {
        q @ ('"' | '\'') => arg[1..].split_once(q)?,
        _ => arg.split_at(arg.find([' ', '\t', '&'])?),
    };
    let literal =
        |c: char| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.' | '@' | '+');
    if !path.chars().all(literal) {
        return None;
    }
    let rest = rest
        .trim_start_matches([' ', '\t'])
        .strip_prefix("&&")?
        .trim_start();
    if rest.is_empty() {
        return None;
    }
    match relative(path, key)? {
        "" => Some(rest.to_owned()),
        sub if sub.starts_with('-') => None,
        sub => Some(format!("cd {sub} && {rest}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/var/lib/neo-tools/workspaces/p_default";

    #[test]
    fn a_folder_under_home_is_recognised_only_for_an_agent() {
        assert_eq!(relative("/home/neo/p_default/a", "p_default"), Some("a"));
        assert_eq!(relative("/home/neo-p-coder/p_coder", "p_coder"), Some(""));
        assert_eq!(relative("/home/ada/p_default", "p_default"), None);
        assert_eq!(relative("/srv/neo/p_default", "p_default"), None);
    }

    #[test]
    fn the_own_folder_is_taken_off_a_path() {
        assert_eq!(relative(HOME, "p_default"), Some(""));
        assert_eq!(relative(&format!("{HOME}/"), "p_default"), Some(""));
        assert_eq!(
            relative(&format!("{HOME}/a/b.rs"), "p_default"),
            Some("a/b.rs")
        );
        assert_eq!(
            relative("/var/lib/neo-tools/profiles/coder/p_coder/x", "p_coder"),
            Some("x")
        );
        assert_eq!(
            relative("/work/workspaces/c_01ab/src", "c_01ab"),
            Some("src")
        );
    }

    #[test]
    fn any_other_path_is_left_alone() {
        for p in [
            "a/b.rs",
            "/etc/passwd",
            "/var/lib/neo-tools/workspaces/p_other/x",
            "/var/lib/neo-tools/workspaces/p_default2",
            "/var/lib/neo-tools/workspaces/p_default/../p_other",
            "/var/lib/neo-tools/workspaces//p_default",
            "/tmp/p_default/x",
            "",
            "/",
        ] {
            assert_eq!(relative(p, "p_default"), None, "{p}");
        }
        assert_eq!(relative("/workspaces/", ""), None);
    }

    #[test]
    fn the_useless_cd_goes_and_the_command_stays() {
        let is = |c: &str, want: &str| {
            assert_eq!(without_cd(c, "p_default").as_deref(), Some(want), "{c}")
        };
        is(&format!("cd {HOME} && npm test"), "npm test");
        is(
            &format!("  cd  {HOME}/&& npm test || true"),
            "npm test || true",
        );
        is(&format!("cd \"{HOME}\" && ls | head"), "ls | head");
        is(
            &format!("cd '{HOME}/app' && npm ci && npm test"),
            "cd app && npm ci && npm test",
        );
        is(&format!("cd {HOME} &&\n  make"), "make");
    }

    #[test]
    fn a_command_whose_meaning_would_change_is_left_alone() {
        for c in [
            "npm test".to_owned(),
            format!("cd {HOME}"),
            format!("cd {HOME} &&"),
            format!("cd {HOME}; ls"),
            format!("cd {HOME} & ls"),
            format!("cd {HOME} || exit 1"),
            format!("cd {HOME} 2>/dev/null && ls"),
            format!("cd {HOME}/$D && ls"),
            format!("cd \"{HOME}/a b\" && ls"),
            format!("cd {HOME}/-x && ls"),
            format!("cdx {HOME} && ls"),
            format!("cd{HOME} && ls"),
            "cd /var/lib/neo-tools/workspaces/p_other && ls".to_owned(),
            "cd /etc && ls".to_owned(),
            "cd é && ls".to_owned(),
            "cd".to_owned(),
            "cd ".to_owned(),
        ] {
            assert_eq!(without_cd(&c, "p_default"), None, "{c}");
        }
    }
}
