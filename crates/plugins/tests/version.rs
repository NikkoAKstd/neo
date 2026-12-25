//! Port de `TestRequiresNeo` (test_plugin_manifest_v2.py) et du gate `requires_neo`.

use neo_plugins::{requires_neo_error, version_satisfies};

#[test]
fn prerelease_spellings_gate() {
    for (spec, current, expected) in [
        (">=99.0.0rc1", "0.21.4", false), // une cible rc ne doit pas être ignorée
        (">=0.23.0", "0.22.0rc1", false), // une version courante rc ne désactive pas tous les gates
        (">=0.21.0", "0.22.0rc1", true),
        (">=1.2.3.post1", "1.2.3", true),
        ("banana", "0.21.4", true), // cible illisible : permissif
    ] {
        assert_eq!(
            version_satisfies(spec, current),
            expected,
            "{spec} / {current}"
        );
    }
}

#[test]
fn comparators_and_conjunctions() {
    assert!(version_satisfies(">=0.19", "0.21.4"));
    assert!(version_satisfies("0.19", "0.21.4")); // version nue = >=
    assert!(version_satisfies(">=0.19,<1", "0.21.4"));
    assert!(!version_satisfies(">=0.19,<0.21", "0.21.4"));
    assert!(version_satisfies("==0.21.4", "0.21.4") && !version_satisfies("!=0.21.4", "0.21.4"));
    assert!(version_satisfies("> 0.21.3", "0.21.4") && !version_satisfies("<= 0.21.3", "0.21.4"));
    assert!(version_satisfies(" >= v0.21 , < 1.0 ", "v0.21.4-rc1+build"));
    assert!(version_satisfies(">=0.21", "garbage!")); // courante illisible : permissif
}

#[test]
fn requires_neo_error_message() {
    assert_eq!(requires_neo_error("", "0.21.4"), None);
    assert_eq!(requires_neo_error(">=0.19", "0.21.4"), None);
    assert_eq!(
        requires_neo_error(">=9.0", "0.21.4").as_deref(),
        Some("requires neo >=9.0, running 0.21.4")
    );
}
