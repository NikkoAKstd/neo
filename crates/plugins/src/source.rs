//! Résolution d'une source d'installation : identifiant -> URL Git et sous-dossier, URL « canonique » sans
//! identifiants, nom de plugin sûr, sous-dossier contenu dans le clone, révision exacte.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::error::{FailureClass, InstallError};
use crate::portable::resolve_lenient;

const URL_SCHEMES: [&str; 5] = ["https://", "http://", "git@", "ssh://", "file://"];
const GITHUB_BROWSER_SEGMENTS: [&str; 10] = [
    "actions", "blob", "commit", "commits", "issues", "pull", "pulls", "releases", "tree", "wiki",
];

/// `http://` et `file://` sont acceptés (CLI seulement) mais signalés : mieux vaut `https://` ou `git@`.
pub fn insecure_scheme(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("file://")
}

fn host_of_ssh(identifier: &str) -> Option<&str> {
    if let Some(rest) = identifier.strip_prefix("ssh://") {
        let authority = rest.split('/').next().unwrap_or("");
        return Some(authority.rsplit('@').next().unwrap_or(""));
    }
    identifier
        .strip_prefix("git@")
        .map(|r| r.split(':').next().unwrap_or(""))
}

/// Transforme un identifiant en URL clonable et sous-dossier optionnel : URL complète, navigateur GitHub
/// (`…/tree/<branche>/<dossier>`), `owner/repo[/dossier]` ou `owner/repo#dossier`. Les identifiants à
/// espaces, caractères de contrôle, ou qui pourraient être pris pour une option de Git sont refusés.
pub fn resolve_git_url(identifier: &str) -> Result<(String, Option<String>), String> {
    let invalid = || {
        format!(
            "Invalid plugin identifier: '{}'. Use a Git URL or 'owner/repo' shorthand (optionally with a subdirectory: 'owner/repo/path/to/plugin').",
            identifier.chars().filter(|c| !c.is_control()).collect::<String>()
        )
    };
    if identifier
        .chars()
        .any(|c| c.is_whitespace() || c.is_control())
        || identifier.starts_with('-')
    {
        return Err(invalid());
    }
    if URL_SCHEMES.iter().any(|s| identifier.starts_with(s)) {
        if host_of_ssh(identifier).is_some_and(|h| h.starts_with('-')) {
            return Err(invalid());
        }
        if let Some(rest) = identifier.strip_prefix("https://github.com/") {
            let path = rest
                .split('?')
                .next()
                .unwrap_or("")
                .split('#')
                .next()
                .unwrap_or("")
                .trim_matches('/');
            let parts: Vec<&str> = path.split('/').collect();
            if parts.len() >= 3
                && !parts[0].is_empty()
                && !parts[1].is_empty()
                && GITHUB_BROWSER_SEGMENTS.contains(&parts[2])
            {
                let repo = parts[1].strip_suffix(".git").unwrap_or(parts[1]);
                let subdir = (parts[2] == "tree" && parts.len() >= 5)
                    .then(|| {
                        parts[4..]
                            .iter()
                            .filter(|p| !p.is_empty())
                            .copied()
                            .collect::<Vec<_>>()
                            .join("/")
                    })
                    .map(|s| s.trim_matches('/').to_string())
                    .filter(|s| !s.is_empty());
                return Ok((
                    format!("https://github.com/{}/{repo}.git", parts[0]),
                    subdir,
                ));
            }
        }
        if let Some((git_url, frag)) = identifier.split_once('#') {
            return Ok((
                git_url.to_string(),
                Some(frag.trim_matches('/').to_string()).filter(|s| !s.is_empty()),
            ));
        }
        if let Some((git_url, subdir)) = identifier.split_once(".git/") {
            return Ok((
                format!("{git_url}.git"),
                Some(subdir.trim_matches('/').to_string()).filter(|s| !s.is_empty()),
            ));
        }
        return Ok((identifier.to_string(), None));
    }
    let (id, fragment) = identifier.split_once('#').unwrap_or((identifier, ""));
    let parts: Vec<&str> = id
        .trim_matches('/')
        .split('/')
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() >= 2 {
        let mut sub: Vec<&str> = parts[2..].to_vec();
        sub.extend(fragment.split('/'));
        let subdir = sub.join("/").trim_matches('/').to_string();
        return Ok((
            format!("https://github.com/{}/{}.git", parts[0], parts[1]),
            Some(subdir).filter(|s| !s.is_empty()),
        ));
    }
    Err(invalid())
}

/// Retire identifiants, requête et fragment d'une URL http(s) ; les autres URL restent telles quelles.
pub fn scrub_git_url(git_url: &str) -> String {
    let lower_scheme = ["https://", "http://"]
        .iter()
        .find(|s| git_url.len() >= s.len() && git_url[..s.len()].eq_ignore_ascii_case(s));
    let Some(scheme) = lower_scheme else {
        return git_url.to_string();
    };
    let rest = &git_url[scheme.len()..];
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let hostport = authority.rsplit('@').next().unwrap_or("");
    let path = tail.split(['?', '#']).next().unwrap_or("");
    if hostport.is_empty() {
        return git_url.to_string();
    }
    format!(
        "{}{}{}",
        scheme.to_ascii_lowercase(),
        hostport.to_lowercase(),
        path
    )
}

/// La source telle qu'on la mémorise : URL expurgée, `#sous-dossier` si besoin.
pub fn canonical_source(git_url: &str, subdir: Option<&str>) -> String {
    let scrubbed = scrub_git_url(git_url);
    match subdir.filter(|s| !s.is_empty()) {
        Some(s) => format!("{scrubbed}#{s}"),
        None => scrubbed,
    }
}

/// Nom du dépôt : dernier composant de l'URL (`git@hôte:dépôt` aussi).
pub fn repo_name_from_url(url: &str) -> String {
    let trimmed = url.trim_end_matches('/');
    let mut name = trimmed
        .strip_suffix(".git")
        .unwrap_or(trimmed)
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_string();
    if name.contains(':') {
        name = name
            .rsplit(':')
            .next()
            .unwrap_or("")
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_string();
    }
    name
}

/// Un SHA de commit complet (40 hexadécimaux), en minuscules ; tout le reste est refusé.
pub fn normalize_exact_revision(r: &str) -> Result<String, String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    if RE
        .get_or_init(|| Regex::new(r"^[0-9a-fA-F]{40}$").expect("regex"))
        .is_match(r)
    {
        Ok(r.to_ascii_lowercase())
    } else {
        Err("--ref must be a full 40-character commit SHA.".into())
    }
}

/// Valide un nom de plugin et rend la cible sûre SOUS `plugins_dir`. `allow_subdir` autorise `/` pour les
/// clés de catégorie (`web/firecrawl`) ; `..` et `\` restent refusés. Une installation atterrit à la racine.
pub fn sanitize_plugin_name(
    name: &str,
    plugins_dir: &Path,
    allow_subdir: bool,
) -> Result<PathBuf, String> {
    let name = if allow_subdir && !name.is_empty() {
        name.trim_matches('/')
    } else {
        name
    };
    if name.is_empty() {
        return Err("Plugin name must not be empty.".into());
    }
    if name == "." || name == ".." {
        return Err(format!(
            "Invalid plugin name '{name}': must not reference the plugins directory itself."
        ));
    }
    if name.chars().any(|c| c.is_control()) {
        return Err("Invalid plugin name: must not contain control characters.".into());
    }
    let forbidden: &[&str] = if allow_subdir {
        &["\\", ".."]
    } else {
        &["/", "\\", ".."]
    };
    if let Some(bad) = forbidden.iter().find(|b| name.contains(**b)) {
        return Err(format!(
            "Invalid plugin name '{name}': must not contain '{bad}'."
        ));
    }
    let target = resolve_lenient(&plugins_dir.join(name));
    let root = resolve_lenient(plugins_dir);
    if target == root {
        return Err(format!(
            "Invalid plugin name '{name}': resolves to the plugins directory itself."
        ));
    }
    if !target.starts_with(&root) {
        return Err(format!(
            "Invalid plugin name '{name}': resolves outside the plugins directory."
        ));
    }
    Ok(target)
}

/// Résout `subdir` DANS le clone : ni `..`, ni chemin absolu, ni lien ne peut en sortir.
pub fn resolve_subdir_within(clone_root: &Path, subdir: &str) -> Result<PathBuf, InstallError> {
    let err = |m: String| InstallError::new(FailureClass::InvalidSource, m);
    let root = resolve_lenient(clone_root);
    let candidate = resolve_lenient(&root.join(subdir));
    if !candidate.starts_with(&root) {
        return Err(err(format!(
            "Plugin subdirectory '{subdir}' escapes the repository."
        )));
    }
    if !candidate.exists() {
        return Err(err(format!(
            "Plugin subdirectory '{subdir}' does not exist in the repository."
        )));
    }
    if !candidate.is_dir() {
        return Err(err(format!(
            "Plugin subdirectory '{subdir}' is not a directory."
        )));
    }
    Ok(candidate)
}
