//! Lancements `npx` que Neo connaît : seuls exemptés du refus des lanceurs de paquets (`mcp.allow_launchers`,
//! `--allow-launchers` du démon MCP). L'exemption est étroite : la commande `npx`, `-y`, puis `@drawio/mcp@x.y.z`
//! (le seul paquet, le serveur MCP officiel de draw.io de jgraph, avec un numéro de version `x.y.z` strictement
//! numérique : ni étiquette, ni intervalle, ni préversion). Un autre paquet ou un argument de plus restent refusés.
//! Le serveur de config et le démon MCP partagent cette règle ; elle est compilée dans le binaire, aucune
//! configuration ne peut l'élargir. Choisir la version (la mettre à jour) est un acte de l'administrateur.

/// Un serveur MCP npm que Neo sait lancer sans `--allow-launchers` : un paquet précis, sa version par défaut,
/// et les outils qu'on n'expose jamais (ceux qui ouvrent un service en ligne, par exemple).
pub struct Pkg {
    /// Le nom de l'entrée `mcp_servers.<server>` et du catalogue.
    pub server: &'static str,
    /// Le paquet npm (`@scope/nom`).
    pub package: &'static str,
    /// La version déclarée à l'ajout (l'administrateur la met à jour depuis la WebUI).
    pub version: &'static str,
    /// Outils exclus de l'entrée déclarée (`tools.exclude`).
    pub exclude: &'static [&'static str],
}

/// La liste fermée, compilée dans le binaire : ajouter un serveur ici = une décision de développement relue,
/// jamais un réglage. Chaque ligne devient une entrée « local » du catalogue, avec sa mise à jour en un clic.
pub const PACKAGES: &[Pkg] = &[Pkg {
    server: "drawio",
    package: "@drawio/mcp",
    version: "1.15.1",
    // Ces trois outils ouvrent l'éditeur en ligne (app.diagrams.net).
    exclude: &["open_drawio_xml", "open_drawio_csv", "open_drawio_mermaid"],
}];

/// La version de `@drawio/mcp` déclarée par défaut.
pub const DRAWIO_MCP_VERSION: &str = "1.15.1";

/// Le paquet d'un serveur du catalogue, s'il se lance ainsi.
pub fn package_for_server(server: &str) -> Option<&'static Pkg> {
    PACKAGES.iter().find(|p| p.server == server)
}

/// Un numéro de version `x.y.z` strictement numérique (`1.15.1`).
pub fn is_plain_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3
        && v.len() <= 20
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 6 && p.bytes().all(|b| b.is_ascii_digit()))
}

impl Pkg {
    /// `-y <paquet>@<version>`.
    pub fn args_for(&self, version: &str) -> [String; 2] {
        ["-y".to_owned(), format!("{}@{version}", self.package)]
    }

    /// Les arguments de la version par défaut.
    pub fn default_args(&self) -> [String; 2] {
        self.args_for(self.version)
    }

    /// La version désignée par ces arguments, s'ils sont exactement `-y <paquet>@x.y.z`.
    pub fn version_of<'a>(&self, args: &'a [String]) -> Option<&'a str> {
        match args {
            [y, pkg] if y == "-y" => pkg
                .strip_prefix(self.package)
                .and_then(|r| r.strip_prefix('@'))
                .filter(|v| is_plain_version(v)),
            _ => None,
        }
    }
}

/// Le paquet de la liste fermée que ce lancement désigne, avec sa version.
pub fn builtin_of<'a>(command: &str, args: &'a [String]) -> Option<(&'static Pkg, &'a str)> {
    let base = std::path::Path::new(command)
        .file_name()
        .and_then(|n| n.to_str());
    if base != Some("npx") {
        return None;
    }
    PACKAGES
        .iter()
        .find_map(|p| p.version_of(args).map(|v| (p, v)))
}

/// Un nom de paquet npm : `nom` ou `@portée/nom`, minuscules, chiffres, `.`, `-`, `_` (rien d'autre : ni URL, ni
/// chemin, ni `..`).
pub fn is_npm_package_name(s: &str) -> bool {
    fn part(p: &str) -> bool {
        !p.is_empty()
            && !p.starts_with(['.', '_', '-'])
            && p.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_')
            })
    }
    if s.len() > 100 {
        return false;
    }
    match s.strip_prefix('@') {
        Some(rest) => rest
            .split_once('/')
            .is_some_and(|(a, b)| part(a) && part(b)),
        None => part(s),
    }
}

/// `npx -y <paquet>@x.y.z` : le paquet et la version, quel que soit le paquet (la liste des paquets permis est dans
/// la configuration du serveur : `mcp.npm_packages`, et `PACKAGES` ci-dessus).
pub fn npx_launch<'a>(command: &str, args: &'a [String]) -> Option<(&'a str, &'a str)> {
    let base = std::path::Path::new(command)
        .file_name()
        .and_then(|n| n.to_str());
    if base != Some("npx") {
        return None;
    }
    match args {
        [y, spec] if y == "-y" => {
            let (pkg, ver) = spec.rsplit_once('@')?;
            (is_npm_package_name(pkg) && is_plain_version(ver)).then_some((pkg, ver))
        }
        _ => None,
    }
}

/// Ce lancement fait-il partie de la liste fermée ? `command` : le programme (seul son nom compte, le chemin est
/// vérifié ailleurs), `args` : ses arguments.
pub fn is_builtin_launch(command: &str, args: &[String]) -> bool {
    builtin_of(command, args).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn npx_launches_and_package_names() {
        let l =
            |c: &str, v: &[&str]| npx_launch(c, &a(v)).map(|(p, v)| (p.to_owned(), v.to_owned()));
        assert_eq!(
            l("/usr/bin/npx", &["-y", "@scope/pkg-x@2.0.10"]),
            Some(("@scope/pkg-x".into(), "2.0.10".into()))
        );
        assert_eq!(
            l("/usr/bin/npx", &["-y", "pkg@1.0.0"]),
            Some(("pkg".into(), "1.0.0".into()))
        );
        for bad in [
            &["-y", "pkg"][..],
            &["-y", "pkg@latest"],
            &["-y", "pkg@1.0.0", "--x"],
            &["pkg@1.0.0"],
            &["-y", "http://x/y@1.0.0"],
            &["-y", "../x@1.0.0"],
            &["-y", "@a@1.0.0"],
            &["-y", "Pkg@1.0.0"],
            &["--yes", "pkg@1.0.0"],
        ] {
            assert!(l("/usr/bin/npx", bad).is_none(), "{bad:?}");
        }
        assert!(l("/usr/bin/uvx", &["-y", "pkg@1.0.0"]).is_none());
        assert!(
            is_npm_package_name("@upstash/context7-mcp")
                && !is_npm_package_name("@/x")
                && !is_npm_package_name("a/b")
        );
    }

    #[test]
    fn only_the_exact_pinned_launch_is_builtin() {
        let ok = a(&["-y", "@drawio/mcp@1.15.1"]);
        assert!(is_builtin_launch("/usr/bin/npx", &ok));
        assert!(!is_builtin_launch("/usr/bin/uvx", &ok));
        assert!(is_builtin_launch(
            "/usr/bin/npx",
            &a(&["-y", "@drawio/mcp@1.15.0"])
        ));
        assert!(!is_builtin_launch(
            "/usr/bin/npx",
            &a(&["-y", "@drawio/mcp"])
        ));
        assert!(!is_builtin_launch(
            "/usr/bin/npx",
            &a(&["-y", "@drawio/mcp@1.15.1", "--x"])
        ));
        assert!(!is_builtin_launch(
            "/usr/bin/npx",
            &a(&["-y", "evil@1.0.0"])
        ));
        assert!(!is_builtin_launch("/usr/bin/node", &ok));
    }
}
