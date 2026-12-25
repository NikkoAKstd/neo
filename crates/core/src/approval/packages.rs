//! Installation de paquets : reconnaissance d'une commande d'installation et réglage
//! `tools.packages`.
//!
//! Trois classes, jugées sur les commandes LUES (guillemets retirés, enveloppes `sudo`/`env`/`sh -c`
//! pelées, voir [`super::shell`]) :
//! - [`Install::System`] : installation hors de l'espace de la session (`apt`, `dnf`, `brew`,
//!   `pip --user`, `npm -g`, `--prefix /usr`...). REFUSÉE par le plancher, quel que soit le réglage,
//!   `yolo` et mode `off` compris ;
//! - [`Install::Workspace`] : installation locale (`pip install` dans un venv, `npm install`,
//!   `cargo add`...). Selon `tools.packages` : `deny` (défaut) la refuse, `approve` la soumet à une
//!   carte À CHAQUE FOIS (ni `yolo`, ni mode `off`/`smart`, ni liste blanche, ni « toujours » ne la
//!   sautent ; refusée dans un run sans humain) ;
//! - [`Install::Script`] : du contenu distant exécuté (`curl | sh`, voir `detect`) ; carte comme
//!   les installations locales quand `tools.packages` est `approve` ; hors de ce réglage la
//!   décision historique reste inchangée.
//!
//! Ce que la reconnaissance ne peut pas voir (nom de programme construit par une expansion,
//! `python -c "import pip; ..."`, un script déjà écrit dans l'espace) n'est pas couvert : la
//! confinement réel est celui du démon (système de fichiers en lecture seule hors espace, réseau).

use serde::{Deserialize, Serialize};

use super::floor::operands;
use super::shell::{exe_name, Cmd, Parsed};

/// `tools.packages`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackagesMode {
    /// Aucune installation (défaut).
    #[default]
    Deny,
    /// Installation dans l'espace de la session, avec une carte à chaque fois.
    Approve,
}

impl PackagesMode {
    /// Le plus strict des deux (`deny` l'emporte).
    pub fn stricter(self, other: PackagesMode) -> PackagesMode {
        if self == PackagesMode::Deny || other == PackagesMode::Deny {
            PackagesMode::Deny
        } else {
            PackagesMode::Approve
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            PackagesMode::Deny => "deny",
            PackagesMode::Approve => "approve",
        }
    }
}

/// Ce qu'une commande installe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Install {
    /// Hors de l'espace de la session : plancher.
    System(&'static str),
    /// Dans l'espace de la session.
    Workspace(&'static str),
    /// Contenu distant exécuté.
    Script,
}

/// Gestionnaires de paquets du système : tout ce qui n'est pas une consultation est refusé.
const SYSTEM_MANAGERS: [&str; 22] = [
    "apt",
    "apt-get",
    "aptitude",
    "dpkg",
    "dnf",
    "dnf5",
    "yum",
    "rpm",
    "zypper",
    "apk",
    "pacman",
    "yay",
    "emerge",
    "snap",
    "flatpak",
    "brew",
    "port",
    "nix-env",
    "pkg",
    "opkg",
    "microdnf",
    "installpkg",
];

/// Premier opérande (sous-commande) d'une consultation sans effet.
const READ_ONLY_VERBS: [&str; 18] = [
    "list",
    "search",
    "show",
    "info",
    "policy",
    "depends",
    "rdepends",
    "query",
    "version",
    "help",
    "--version",
    "--help",
    "-v",
    "-h",
    "-q",
    "-s",
    "-l",
    "madison",
];

const MAX_LAYER_WORDS: usize = 512;

fn arg_is(a: &str, long: &str) -> bool {
    a == long || a.strip_prefix(long).is_some_and(|r| r.starts_with('='))
}

/// Option courte présente dans un paquet de lettres (`-gD`), hors `--long`.
fn has_short(args: &[String], c: char) -> bool {
    args.iter()
        .any(|a| a.starts_with('-') && !a.starts_with("--") && a.len() > 1 && a[1..].contains(c))
}

/// Valeur d'une option longue ou courte (`--prefix=/x`, `--prefix /x`, `-t /x`).
fn option_values<'a>(args: &'a [String], longs: &[&str], shorts: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        for l in longs {
            if let Some(v) = a.strip_prefix(l).and_then(|r| r.strip_prefix('=')) {
                out.push(v);
            } else if a == *l {
                if let Some(n) = args.get(i + 1) {
                    out.push(n.as_str());
                }
            }
        }
        for s in shorts {
            if a == *s {
                if let Some(n) = args.get(i + 1) {
                    out.push(n.as_str());
                }
            } else if a.starts_with(s) && a.len() > s.len() && !a.starts_with("--") {
                out.push(&a[s.len()..]);
            }
        }
        i += 1;
    }
    out
}

/// Une destination qui sort de l'espace : chemin absolu, `~`, `..`, ou une expansion.
fn leaves_workspace(path: &str) -> bool {
    path.starts_with('/')
        || path.starts_with('~')
        || path.contains("..")
        || path.contains('$')
        || path.contains('`')
}

fn pip_install(args: &[String]) -> Option<Install> {
    let ops = operands(args);
    let verb = ops.first().copied()?;
    if !matches!(verb, "install" | "download" | "wheel") {
        return None;
    }
    if args.iter().any(|a| {
        arg_is(a, "--user") || arg_is(a, "--break-system-packages") || arg_is(a, "--system")
    }) {
        return Some(Install::System("pip --user / --break-system-packages"));
    }
    if option_values(
        args,
        &["--target", "--prefix", "--root", "--root-user-action"],
        &["-t"],
    )
    .iter()
    .any(|v| leaves_workspace(v))
    {
        return Some(Install::System("pip target outside the workspace"));
    }
    Some(Install::Workspace("pip"))
}

fn js_install(exe: &str, args: &[String]) -> Option<Install> {
    let ops = operands(args);
    // `yarn global add`, `pnpm -g`, `npm -g` : installation globale.
    let global = args
        .iter()
        .any(|a| arg_is(a, "--global") || arg_is(a, "--location") && a != "--location=project")
        || has_short(args, 'g')
        || args.iter().any(|a| a == "--location=global")
        || (exe == "yarn" && ops.first() == Some(&"global"));
    let verb = if exe == "yarn" && ops.first() == Some(&"global") {
        ops.get(1)
    } else {
        ops.first()
    }
    .copied();
    let installs = match (exe, verb) {
        ("npx" | "bunx" | "pnpx", _) => true,
        ("yarn", None) => true, // `yarn` seul installe
        (_, Some(v)) => matches!(
            v,
            "install"
                | "i"
                | "add"
                | "ci"
                | "update"
                | "up"
                | "upgrade"
                | "dlx"
                | "exec"
                | "x"
                | "link"
                | "ln"
                | "install-test"
                | "it"
                | "create"
                | "init"
                | "rebuild"
        ),
        _ => false,
    };
    if !installs {
        return None;
    }
    if global {
        return Some(Install::System("global npm install"));
    }
    if option_values(
        args,
        &["--prefix", "--global-dir", "--global-folder", "--cwd"],
        &[],
    )
    .iter()
    .any(|v| leaves_workspace(v))
    {
        return Some(Install::System("npm prefix outside the workspace"));
    }
    Some(Install::Workspace("npm"))
}

fn cargo_install(args: &[String]) -> Option<Install> {
    // `cargo +nightly install` : la bascule de chaîne d'outils n'est pas une sous-commande.
    let verb = args
        .iter()
        .find(|a| !a.starts_with('-') && !a.starts_with('+'))?;
    if !matches!(
        verb.as_str(),
        "install" | "add" | "fetch" | "update" | "vendor" | "binstall"
    ) {
        return None;
    }
    if option_values(args, &["--root"], &[])
        .iter()
        .any(|v| leaves_workspace(v))
    {
        return Some(Install::System(
            "cargo install --root outside the workspace",
        ));
    }
    Some(Install::Workspace("cargo"))
}

fn layer_install(layer: &[String]) -> Option<Install> {
    if layer.len() > MAX_LAYER_WORDS {
        return None;
    }
    let exe = exe_name(layer.first()?);
    let args = &layer[1..];
    if SYSTEM_MANAGERS.contains(&exe.as_str()) {
        // `pacman` : `-Q...` (requêtes) et `-F` ne changent rien ; `-S`, `-U`, `-R` oui.
        if exe == "pacman" {
            let writes = args.iter().any(|a| {
                !a.starts_with("--")
                    && (a.starts_with("-S") || a.starts_with("-U") || a.starts_with("-R"))
            });
            return writes.then_some(Install::System("system package manager"));
        }
        // Les autres : refusé sauf consultation (`list`, `search`, `show`, `-l`...). Sans
        // sous-commande lisible, seules les options de consultation sont tolérées.
        let read_only = match operands(args).first().copied() {
            None => args.iter().all(|a| READ_ONLY_VERBS.contains(&a.as_str())),
            Some(v) => READ_ONLY_VERBS.contains(&v),
        };
        return (!read_only).then_some(Install::System("system package manager"));
    }
    match exe.as_str() {
        "pip" | "pip2" | "pip3" => return pip_install(args),
        "pipx" | "pip-compile" => {
            return matches!(
                operands(args).first().copied(),
                Some("install" | "run" | "upgrade")
            )
            .then_some(Install::Workspace("pipx"))
        }
        "uv" => {
            let ops = operands(args);
            return match ops.first().copied() {
                Some("pip") => {
                    let rest: Vec<String> = args
                        .iter()
                        .skip_while(|a| a.as_str() != "pip")
                        .skip(1)
                        .cloned()
                        .collect();
                    pip_install(&rest).map(|i| {
                        if matches!(i, Install::System(_)) {
                            i
                        } else {
                            Install::Workspace("uv")
                        }
                    })
                }
                Some("add" | "sync" | "tool" | "run" | "lock") => Some(Install::Workspace("uv")),
                _ => None,
            };
        }
        "uvx" => return Some(Install::Workspace("uv")),
        "poetry" | "pdm" | "hatch" | "pipenv" => {
            return matches!(
                operands(args).first().copied(),
                Some("install" | "add" | "update" | "sync")
            )
            .then_some(Install::Workspace("python"))
        }
        "conda" | "mamba" | "micromamba" => {
            return matches!(
                operands(args).first().copied(),
                Some("install" | "create" | "update" | "upgrade")
            )
            .then_some(Install::System("conda"))
        }
        "npm" | "pnpm" | "yarn" | "bun" | "npx" | "bunx" | "pnpx" => {
            return js_install(exe.as_str(), args)
        }
        "cargo" => return cargo_install(args),
        "go" => {
            return match operands(args).first().copied() {
                Some("install" | "get") => Some(Install::Workspace("go")),
                Some("mod") if operands(args).get(1) == Some(&"download") => {
                    Some(Install::Workspace("go"))
                }
                _ => None,
            }
        }
        "gem" => {
            return matches!(operands(args).first().copied(), Some("install" | "update"))
                .then_some(Install::Workspace("gem"))
        }
        "bundle" | "bundler" => {
            return matches!(
                operands(args).first().copied(),
                Some("install" | "update" | "add")
            )
            .then_some(Install::Workspace("bundler"))
        }
        "composer" => {
            return matches!(
                operands(args).first().copied(),
                Some("install" | "require" | "update")
            )
            .then_some(Install::Workspace("composer"))
        }
        // `python -m pip install ...`
        e if super::shell::interpreter_family(e) == Some("python") => {
            let pos = args.iter().position(|a| a == "-m")?;
            if args.get(pos + 1).map(String::as_str) == Some("pip") {
                return pip_install(&args[pos + 2..]);
            }
            if args.get(pos + 1).map(String::as_str) == Some("ensurepip") {
                return Some(Install::Workspace("pip"));
            }
        }
        _ => {}
    }
    None
}

fn cmd_install(c: &Cmd) -> Option<Install> {
    // Le pire de toutes les couches : le système avant le local.
    let mut found = None;
    for l in &c.layers {
        match layer_install(l) {
            Some(i @ Install::System(_)) => return Some(i),
            Some(i) => found = found.or(Some(i)),
            None => {}
        }
    }
    found
}

/// L'installation que cette commande lue fait, `None` sinon. Le système l'emporte sur le local,
/// le local sur le script distant.
pub fn classify(parsed: &Parsed, original: &str) -> Option<Install> {
    let mut best: Option<Install> = None;
    for c in &parsed.cmds {
        match cmd_install(c) {
            Some(i @ Install::System(_)) => return Some(i),
            Some(i) => best = best.or(Some(i)),
            None => {}
        }
    }
    if best.is_some() {
        return best;
    }
    // Contenu distant exécuté : les règles de `detect`, par leur motif.
    match super::detect::dangerous(original, parsed) {
        Some(d)
            if d.starts_with("pipe remote content")
                || d.starts_with("execute remote")
                || d.starts_with("execute a just-downloaded file") =>
        {
            Some(Install::Script)
        }
        _ => None,
    }
}
