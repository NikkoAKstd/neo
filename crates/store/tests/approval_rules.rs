//! Table `approval_rules`: what a person keeps accepting, and the rules made of it.

use neo_store::{ApprovalHabit, Store};

fn habit(owner: &str, command: &str) -> ApprovalHabit {
    ApprovalHabit {
        owner: owner.into(),
        profile: "default".into(),
        place: "here".into(),
        command: command.into(),
    }
}

#[tokio::test]
async fn a_rule_is_made_of_what_was_accepted_and_stays_with_its_person() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(&d.path().join("h.db")).unwrap();
    let h = habit("Alice@example.com", "cargo test …");
    assert!(!s.approval_rule_make(&h).await.unwrap(), "never accepted");
    for n in 1..=3 {
        s.approval_answered(&h, true).await.unwrap();
        assert_eq!(s.approval_rule_use(&h).await.unwrap(), (false, n));
    }
    s.approval_answered(&h, false).await.unwrap();
    assert_eq!(s.approval_rule_use(&h).await.unwrap(), (false, 0));

    s.approval_answered(&h, true).await.unwrap();
    assert!(s.approval_rule_make(&h).await.unwrap());
    let same = habit("alice@example.com", "cargo test …");
    assert_eq!(s.approval_rule_use(&same).await.unwrap(), (true, 0));
    // A refusal does not remove a rule: only the person does, from the list.
    s.approval_answered(&h, false).await.unwrap();
    for other in [
        habit("bob@example.com", "cargo test …"),
        habit("alice@example.com", "cargo test"),
        ApprovalHabit {
            place: "there".into(),
            ..same.clone()
        },
        ApprovalHabit {
            profile: "work".into(),
            ..same.clone()
        },
    ] {
        assert_eq!(s.approval_rule_use(&other).await.unwrap(), (false, 0));
    }

    let rules = s.approval_rules_of("ALICE@example.com").await.unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(
        (rules[0].command.as_str(), rules[0].used),
        ("cargo test …", 1)
    );
    assert!(rules[0].used_at.is_some());
    assert!(s
        .approval_rules_of("bob@example.com")
        .await
        .unwrap()
        .is_empty());
    let id = &rules[0].id;
    assert!(!s.approval_rule_delete("bob@example.com", id).await.unwrap());
    assert!(s
        .approval_rule_delete("alice@example.com", id)
        .await
        .unwrap());
    assert_eq!(s.approval_rule_use(&same).await.unwrap(), (false, 0));
}

#[tokio::test]
async fn counts_are_bounded_and_leave_with_their_agent_or_their_person() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(&d.path().join("h.db")).unwrap();
    let rule = habit("a", "kept");
    s.approval_answered(&rule, true).await.unwrap();
    s.approval_rule_make(&rule).await.unwrap();
    for n in 0..210 {
        s.approval_answered(&habit("a", &format!("c{n}")), true)
            .await
            .unwrap();
    }
    let mut left = 0;
    for n in 0..210 {
        let (_, times) = s
            .approval_rule_use(&habit("a", &format!("c{n}")))
            .await
            .unwrap();
        left += times;
    }
    assert_eq!(left, 200);
    assert!(s.approval_rule_use(&rule).await.unwrap().0);
    s.forget_profile_approvals("default").await.unwrap();
    assert!(s.approval_rules_of("a").await.unwrap().is_empty());

    s.approval_answered(&rule, true).await.unwrap();
    s.approval_rule_make(&rule).await.unwrap();
    s.purge_user("A").await.unwrap();
    assert!(s.approval_rules_of("a").await.unwrap().is_empty());
}
