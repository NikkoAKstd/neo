//! Règles d'architecture du workspace, vérifiées sur la sortie de `cargo metadata`.

use cargo_metadata::{DependencyKind, MetadataCommand};
use std::path::PathBuf;

const MEMBERS: [&str; 10] = [
    "neo-protocol",
    "neo-core",
    "neo-tools",
    "neo-store",
    "neo-extensions",
    "neo-plugins",
    "neo-server",
    "neo-cli",
    "neo-gate",
    "neo-testkit",
];

/// Un paquet du workspace et ses dépendances internes (nom, genre).
type Graph = Vec<(String, Vec<(String, DependencyKind)>)>;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("racine du workspace")
}

/// Renvoie la liste des violations des règles d'architecture (vide si tout est conforme).
///
/// « protocol sans dépendance interne » et « core ne dépend que de protocol »
/// ne concernent que les dépendances normales et de build ; une dev-dependency sur
/// `neo-testkit` reste permise partout.
fn violations(graph: &Graph) -> Vec<String> {
    let mut out = Vec::new();
    for (name, deps) in graph {
        for (dep, kind) in deps {
            let non_dev = *kind != DependencyKind::Development;
            if name == "neo-protocol" && non_dev {
                out.push(format!(
                    "protocol ne doit avoir aucune dépendance interne : {dep}"
                ));
            }
            // La porte d'entrée garde les comptes : rien du serveur, ni de ce que l'agent atteint, n'y entre.
            if name == "neo-gate" {
                out.push(format!("gate ne dépend d'aucun crate interne : {dep}"));
            }
            if name == "neo-core" && non_dev && dep != "neo-protocol" {
                out.push(format!("core ne dépend que de protocol : {dep}"));
            }
            if name == "neo-extensions" && non_dev && dep != "neo-core" && dep != "neo-protocol" {
                out.push(format!(
                    "extensions ne dépend que de core et protocol : {dep}"
                ));
            }
            // Plugins : ni server ni cli (ils assemblent), ni tools ni extensions : le crate lit
            // des fichiers et n'exécute aucun code tiers ; l'exécution passe par le démon d'outils.
            if name == "neo-plugins"
                && non_dev
                && ["neo-server", "neo-cli", "neo-tools", "neo-extensions"].contains(&dep.as_str())
            {
                out.push(format!(
                    "plugins ne dépend ni de server, cli, tools ni extensions : {dep}"
                ));
            }
            // `server` et `cli` assemblent le tout : la CLI réutilise l'assemblage du
            // serveur, seule exception ; aucun autre crate ne dépend de l'un ou de l'autre.
            let cli_on_server = name == "neo-cli" && dep == "neo-server";
            if (dep == "neo-server" || dep == "neo-cli") && !cli_on_server {
                out.push(format!("{name} dépend de {dep} (interdit)"));
            }
            if dep == "neo-testkit" && *kind != DependencyKind::Development {
                out.push(format!("{name} : testkit uniquement en dev-dependencies"));
            }
        }
    }
    out
}

fn dep(name: &str, kind: DependencyKind) -> (String, DependencyKind) {
    (name.to_string(), kind)
}

#[test]
fn workspace_dependency_rules() {
    let metadata = MetadataCommand::new()
        .manifest_path(workspace_root().join("Cargo.toml"))
        .no_deps()
        .exec()
        .expect("cargo metadata");

    for name in MEMBERS {
        assert!(
            metadata.packages.iter().any(|p| p.name == name),
            "membre manquant : {name}"
        );
    }

    let graph: Graph = metadata
        .packages
        .iter()
        .map(|pkg| {
            let deps = pkg
                .dependencies
                .iter()
                .filter(|d| MEMBERS.contains(&d.name.as_str()))
                .map(|d| dep(&d.name, d.kind))
                .collect();
            (pkg.name.clone(), deps)
        })
        .collect();

    let v = violations(&graph);
    assert!(v.is_empty(), "violations : {v:?}");
}

#[test]
fn rules_detect_violations_and_allow_dev_testkit() {
    use DependencyKind::{Build, Development, Normal};

    let g = |name: &str, deps: Vec<(String, DependencyKind)>| -> Graph {
        vec![(name.to_string(), deps)]
    };

    // Autorisé : dev-dependency sur testkit depuis protocol et core, core -> protocol.
    let ok: Graph = vec![
        ("neo-protocol".into(), vec![dep("neo-testkit", Development)]),
        (
            "neo-core".into(),
            vec![dep("neo-protocol", Normal), dep("neo-testkit", Development)],
        ),
    ];
    assert!(violations(&ok).is_empty());

    // La CLI peut dépendre du serveur, pas l'inverse ni un autre crate.
    let cli: Graph = vec![("neo-cli".into(), vec![dep("neo-server", Normal)])];
    assert!(violations(&cli).is_empty());
    let reverse: Graph = vec![("neo-server".into(), vec![dep("neo-cli", Normal)])];
    assert!(!violations(&reverse).is_empty());
    let other: Graph = vec![("neo-store".into(), vec![dep("neo-server", Normal)])];
    assert!(!violations(&other).is_empty());

    // Interdit : dépendances normales/build de protocol, core hors protocol, server/cli, testkit non-dev.
    assert!(!violations(&g("neo-protocol", vec![dep("neo-core", Normal)])).is_empty());
    assert!(!violations(&g("neo-protocol", vec![dep("neo-tools", Build)])).is_empty());
    assert!(!violations(&g("neo-protocol", vec![dep("neo-testkit", Normal)])).is_empty());
    assert!(!violations(&g("neo-core", vec![dep("neo-store", Normal)])).is_empty());
    assert!(!violations(&g("neo-extensions", vec![dep("neo-store", Normal)])).is_empty());
    assert!(!violations(&g("neo-extensions", vec![dep("neo-tools", Build)])).is_empty());
    assert!(violations(&g(
        "neo-extensions",
        vec![
            dep("neo-core", Normal),
            dep("neo-protocol", Normal),
            dep("neo-testkit", Development)
        ]
    ))
    .is_empty());
    assert!(!violations(&g("neo-store", vec![dep("neo-server", Development)])).is_empty());
    assert!(!violations(&g("neo-store", vec![dep("neo-cli", Normal)])).is_empty());
    assert!(!violations(&g("neo-tools", vec![dep("neo-testkit", Build)])).is_empty());

    // Plugins : peut dépendre de protocol, core et store ; jamais de server, cli, tools, extensions.
    let plugins_ok: Graph = vec![(
        "neo-plugins".into(),
        vec![
            dep("neo-protocol", Normal),
            dep("neo-store", Normal),
            dep("neo-testkit", Development),
        ],
    )];
    assert!(violations(&plugins_ok).is_empty());
    for bad in ["neo-server", "neo-cli", "neo-tools", "neo-extensions"] {
        assert!(
            !violations(&g("neo-plugins", vec![dep(bad, Normal)])).is_empty(),
            "plugins -> {bad} doit être interdit"
        );
    }
    // L'assembleur peut dépendre de plugins ; core et extensions non.
    assert!(violations(&g("neo-server", vec![dep("neo-plugins", Normal)])).is_empty());
    assert!(violations(&g("neo-cli", vec![dep("neo-plugins", Normal)])).is_empty());
    assert!(!violations(&g("neo-core", vec![dep("neo-plugins", Normal)])).is_empty());
    assert!(!violations(&g("neo-extensions", vec![dep("neo-plugins", Normal)])).is_empty());
}
