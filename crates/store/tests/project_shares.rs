//! Partage de projets entre profils : visible pour les profils choisis (ou tous), jamais modifiable
//! par un autre que son propriétaire, supprimé avec le projet.

use neo_store::{NewProject, ProjectPatch, Store, StoreError, SHARE_ALL};

fn open() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    (dir, store)
}

async fn project(s: &Store, owner: &str, name: &str) -> String {
    // Listings are ordered by creation time in milliseconds: never two in the same one.
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    s.create_project(
        owner,
        NewProject {
            name: name.into(),
            folders: vec![format!("/work/{name}")],
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .id
}

fn names(list: &[neo_store::Project]) -> Vec<String> {
    list.iter().map(|p| p.name.clone()).collect()
}

#[tokio::test]
async fn a_project_is_private_until_its_owner_shares_it() {
    let (_d, s) = open();
    let id = project(&s, "coder", "app").await;
    assert_eq!(
        names(&s.list_projects_visible("coder").await.unwrap()),
        ["app"]
    );
    assert!(s.list_projects_visible("veille").await.unwrap().is_empty());
    assert!(matches!(
        s.get_project_visible("veille", &id).await,
        Err(StoreError::NotFound(_))
    ));
    // The owner-scoped listing never includes what others share.
    assert!(s.list_projects("veille").await.unwrap().is_empty());
}

#[tokio::test]
async fn sharing_by_name_shows_the_project_to_those_profiles_only() {
    let (_d, s) = open();
    let id = project(&s, "coder", "app").await;
    let p = s
        .set_project_shares(
            "coder",
            &id,
            vec!["veille".into(), "ops".into(), "veille".into()],
        )
        .await
        .unwrap();
    assert_eq!(p.shared_with, ["ops", "veille"], "sorted, no duplicate");
    for (viewer, sees) in [
        ("veille", true),
        ("ops", true),
        ("coder", true),
        ("autre", false),
    ] {
        let seen = s.get_project_visible(viewer, &id).await.is_ok();
        assert_eq!(seen, sees, "{viewer}");
        assert_eq!(
            s.list_projects_visible(viewer).await.unwrap().len(),
            usize::from(sees),
            "{viewer}"
        );
    }
    // A shared project keeps its owner and its folders.
    let seen = s.get_project_visible("veille", &id).await.unwrap();
    assert_eq!(
        (seen.profile.as_str(), seen.folders.clone()),
        ("coder", vec!["/work/app".to_string()])
    );
    assert!(seen.visible_to("veille") && !seen.visible_to("autre"));
}

#[tokio::test]
async fn sharing_with_everyone_wins_and_the_owner_is_never_listed() {
    let (_d, s) = open();
    let id = project(&s, "coder", "app").await;
    let p = s
        .set_project_shares(
            "coder",
            &id,
            vec!["veille".into(), SHARE_ALL.into(), "coder".into()],
        )
        .await
        .unwrap();
    assert_eq!(p.shared_with, [SHARE_ALL]);
    assert!(s.get_project_visible("n-importe-qui", &id).await.is_ok());
    // The owner named among the others is dropped.
    let p = s
        .set_project_shares("coder", &id, vec!["coder".into(), "ops".into()])
        .await
        .unwrap();
    assert_eq!(p.shared_with, ["ops"]);
}

#[tokio::test]
async fn an_empty_list_stops_sharing() {
    let (_d, s) = open();
    let id = project(&s, "coder", "app").await;
    s.set_project_shares("coder", &id, vec![SHARE_ALL.into()])
        .await
        .unwrap();
    let p = s.set_project_shares("coder", &id, vec![]).await.unwrap();
    assert!(p.shared_with.is_empty());
    assert!(s.get_project_visible("veille", &id).await.is_err());
}

#[tokio::test]
async fn only_the_owner_changes_shares_updates_or_deletes() {
    let (_d, s) = open();
    let id = project(&s, "coder", "app").await;
    s.set_project_shares("coder", &id, vec![SHARE_ALL.into()])
        .await
        .unwrap();
    // A profile it is shared with can see it, and nothing more.
    assert!(matches!(
        s.set_project_shares("veille", &id, vec![]).await,
        Err(StoreError::NotFound(_))
    ));
    let patch = ProjectPatch {
        name: Some("hijack".into()),
        ..Default::default()
    };
    assert!(matches!(
        s.update_project("veille", &id, patch).await,
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        s.delete_project("veille", &id).await,
        Err(StoreError::NotFound(_))
    ));
    assert_eq!(
        s.get_project_visible("coder", &id).await.unwrap().name,
        "app"
    );
}

#[tokio::test]
async fn names_must_look_like_profile_names_and_are_bounded() {
    let (_d, s) = open();
    let id = project(&s, "coder", "app").await;
    for bad in ["", "Has Space", "../x", "a/b", "x".repeat(200).as_str()] {
        let r = s.set_project_shares("coder", &id, vec![bad.into()]).await;
        assert!(
            matches!(r, Err(StoreError::InvalidContent(_))),
            "{bad:?}: {r:?}"
        );
    }
    let many: Vec<String> = (0..70).map(|i| format!("p{i}")).collect();
    assert!(matches!(
        s.set_project_shares("coder", &id, many).await,
        Err(StoreError::InvalidContent(_))
    ));
    // Nothing was written by the refusals.
    assert!(s
        .get_project_visible("coder", &id)
        .await
        .unwrap()
        .shared_with
        .is_empty());
    // Names are normalised like every profile name (case and surrounding spaces).
    let p = s
        .set_project_shares("coder", &id, vec!["  Veille ".into()])
        .await
        .unwrap();
    assert_eq!(p.shared_with, ["veille"]);
}

#[tokio::test]
async fn deleting_a_project_removes_its_shares() {
    let (_d, s) = open();
    let id = project(&s, "coder", "app").await;
    s.set_project_shares("coder", &id, vec!["veille".into()])
        .await
        .unwrap();
    s.delete_project("coder", &id).await.unwrap();
    assert!(s.list_projects_visible("veille").await.unwrap().is_empty());
    // A new project must not inherit a share by id reuse.
    let id2 = project(&s, "coder", "other").await;
    assert!(s.get_project_visible("veille", &id2).await.is_err());
}

#[tokio::test]
async fn shared_projects_are_listed_oldest_first_with_the_viewers_own() {
    let (_d, s) = open();
    let a = project(&s, "coder", "alpha").await;
    let _own = project(&s, "veille", "beta").await;
    let c = project(&s, "coder", "gamma").await;
    s.set_project_shares("coder", &a, vec!["veille".into()])
        .await
        .unwrap();
    s.set_project_shares("coder", &c, vec![SHARE_ALL.into()])
        .await
        .unwrap();
    assert_eq!(
        names(&s.list_projects_visible("veille").await.unwrap()),
        ["alpha", "beta", "gamma"]
    );
}
