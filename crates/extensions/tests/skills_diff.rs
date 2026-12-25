//! Diff unifié montré par les cartes d'approbation. Cas propres à neo.

use neo_extensions::skills::diff::{files_diff, unified_diff};

#[test]
fn identical_texts_have_no_diff() {
    assert_eq!(unified_diff("f", "a\nb", "a\nb"), "");
}

#[test]
fn a_change_shows_context_and_both_sides() {
    let d = unified_diff(
        "SKILL.md",
        "a\nb\nc\nd\ne\nf\ng\nh",
        "a\nb\nc\nX\ne\nf\ng\nh",
    );
    assert!(
        d.starts_with("--- a/SKILL.md\n+++ b/SKILL.md\n@@ -1,7 +1,7 @@\n"),
        "{d}"
    );
    assert!(d.contains("\n-d\n+X\n"), "{d}");
    assert!(
        !d.contains("\n h"),
        "context is limited to three lines: {d}"
    );
}

#[test]
fn distant_changes_make_two_hunks() {
    let old: Vec<String> = (0..40).map(|i| format!("l{i}")).collect();
    let mut new = old.clone();
    new[2] = "A".into();
    new[35] = "B".into();
    let d = unified_diff("f", &old.join("\n"), &new.join("\n"));
    assert_eq!(d.matches("@@ -").count(), 2, "{d}");
}

#[test]
fn creation_and_deletion_are_complete() {
    let d = unified_diff("f", "", "one\ntwo");
    assert!(d.contains("@@ -0,0 +1,2 @@\n+one\n+two\n"), "{d}");
    let d = unified_diff("f", "one\ntwo", "");
    assert!(d.contains("@@ -1,2 +0,0 @@\n-one\n-two\n"), "{d}");
}

#[test]
fn the_diff_is_never_truncated() {
    let old: Vec<String> = (0..3000).map(|i| format!("old{i}")).collect();
    let new: Vec<String> = (0..3000).map(|i| format!("new{i}")).collect();
    let d = unified_diff("big", &old.join("\n"), &new.join("\n"));
    assert_eq!(
        d.lines()
            .filter(|l| l.starts_with('-') && !l.starts_with("---"))
            .count(),
        3000
    );
    assert_eq!(
        d.lines()
            .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
            .count(),
        3000
    );
}

#[test]
fn folders_show_added_removed_and_changed_files() {
    let f = |p: &str, t: &str| (p.to_owned(), t.as_bytes().to_vec());
    let old = vec![f("SKILL.md", "a\nb"), f("references/gone.md", "bye")];
    let new = vec![f("SKILL.md", "a\nc"), f("references/new.md", "hi")];
    let d = files_diff(&old, &new);
    assert!(d.contains("new file: references/new.md"), "{d}");
    assert!(d.contains("deleted file: references/gone.md"), "{d}");
    assert!(d.contains("-b\n+c"), "{d}");
    assert_eq!(files_diff(&old, &old), "");
}
