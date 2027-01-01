//! `examples` of `profile.yaml`: four requests at most, shown in an empty conversation.

use neo_store::profile::parse_profile_meta;

#[test]
fn examples_are_trimmed_and_bounded() {
    let long = "x".repeat(300);
    let yaml = format!("examples: ['  Draft the payroll  ', '', {long}, b, c, d]\n");
    let report = parse_profile_meta(&yaml);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(report.meta.examples.len(), 4);
    assert_eq!(report.meta.examples[0], "Draft the payroll");
    assert_eq!(report.meta.examples[1].len(), 200);
}
