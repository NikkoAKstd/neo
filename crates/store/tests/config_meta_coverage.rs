//! L'éditeur de configuration de la WebUI (`web/src/lib/configMeta.ts`) donne à chaque réglage un libellé,
//! une aide et un type de champ. Ce test relie le catalogue au schéma : un réglage ajouté à `config.yaml` sans
//! fiche, ou une fiche qui vise une clé inexistante (faute de frappe, réglage retiré), fait échouer la CI.

use neo_store::config::Config;
use neo_store::config_edit::flatten;
use std::collections::BTreeSet;

/// Réglages que l'éditeur laisse à d'autres écrans (`crates/server/src/rest/server_config.rs`, `ELSEWHERE`).
fn elsewhere(k: &str) -> bool {
    k == "data_dir"
        || ["providers", "models", "mcp_servers"]
            .iter()
            .any(|p| k == *p || k.starts_with(&format!("{p}.")))
}

fn catalogue() -> BTreeSet<String> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../web/src/lib/configMeta.ts"
    );
    let src = std::fs::read_to_string(path).expect("web/src/lib/configMeta.ts");
    // Les fiches : `  "clé.pointée": e(` ou `  clé: e(` en début de ligne, dans `META`.
    let start = src.find("export const META").expect("META");
    src[start..]
        .lines()
        .filter_map(|l| {
            let l = l.strip_prefix("  ")?;
            let (k, rest) = l.split_once(": e(")?;
            let _ = rest;
            let k = k.trim_matches('"');
            (!k.is_empty()
                && k.chars()
                    .all(|c| c.is_ascii_lowercase() || c == '_' || c == '.'))
            .then(|| k.to_owned())
        })
        .collect()
}

#[test]
fn every_setting_of_the_schema_has_a_card_and_every_card_a_setting() {
    let home = std::path::Path::new("/nonexistent-neo-home");
    let schema: BTreeSet<String> =
        flatten(&serde_json::to_value(Config::default_for(home)).unwrap())
            .into_keys()
            .filter(|k| !elsewhere(k))
            .collect();
    let cards = catalogue();
    let missing: Vec<_> = schema.difference(&cards).collect();
    let unknown: Vec<_> = cards.difference(&schema).collect();
    assert!(
        missing.is_empty(),
        "réglages sans fiche dans web/src/lib/configMeta.ts : {missing:?}"
    );
    assert!(
        unknown.is_empty(),
        "fiches de configMeta.ts sans réglage au schéma : {unknown:?}"
    );
}
