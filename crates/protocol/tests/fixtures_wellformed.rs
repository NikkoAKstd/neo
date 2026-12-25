//! Contract fixtures harvested from the app's own sources.
//! Every fixture must carry a `source` and a valid `frame`; every `observé`
//! entry of `docs/fr/contributing/contract/tier1.md` must have its `<id>.json` fixture.

use std::fs;
use std::path::PathBuf;

use serde_json::Value;

fn contract_dir() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/contract"))
}

fn fixtures_dir() -> PathBuf {
    contract_dir().join("fixtures")
}

fn tier1_path() -> PathBuf {
    PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/fr/contributing/contract/tier1.md"
    ))
}

/// (id, status) of every table row whose first cell is a backticked id.
fn tier1_entries() -> Vec<(String, String)> {
    let text =
        fs::read_to_string(tier1_path()).expect("docs/fr/contributing/contract/tier1.md readable");
    text.lines()
        .filter(|l| l.trim_start().starts_with('|'))
        .filter_map(|l| {
            let cells: Vec<&str> = l
                .trim()
                .trim_matches('|')
                .split('|')
                .map(str::trim)
                .collect();
            let id = cells.first()?.strip_prefix('`')?.strip_suffix('`')?;
            let status = cells.get(1)?;
            Some((id.to_string(), (*status).to_string()))
        })
        .collect()
}

#[test]
fn every_fixture_has_source_and_valid_frame() {
    let mut count = 0;
    for entry in fs::read_dir(fixtures_dir()).expect("tests/contract/fixtures exists") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let name = path.display().to_string();
        let value: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let source = value["source"].as_str().unwrap_or_default();
        assert!(!source.trim().is_empty(), "{name}: empty source");
        assert!(source.contains(':'), "{name}: source must cite file:line");
        assert_eq!(value["kind"], "static", "{name}: kind must be static");
        assert!(
            value.get("frame").is_some_and(|f| !f.is_null()),
            "{name}: missing frame"
        );
        count += 1;
    }
    assert!(count > 0, "no fixtures found");
}

#[test]
fn every_observed_entry_has_a_fixture() {
    let entries = tier1_entries();
    assert!(!entries.is_empty(), "tier1.md has no entries");
    let mut observed = 0;
    for (id, status) in &entries {
        assert!(
            status == "observé" || status == "à enregistrer" || status == "enregistré",
            "{id}: bad status {status:?}"
        );
        if status == "observé" {
            observed += 1;
            let f = fixtures_dir().join(format!("{id}.json"));
            assert!(f.exists(), "{id}: missing fixture {}", f.display());
        }
    }
    assert!(observed > 0, "no observed entries");
}
