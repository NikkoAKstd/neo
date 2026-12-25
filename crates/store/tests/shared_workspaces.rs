use neo_store::shared_workspaces::{Mode, Role};
use neo_store::{Store, StoreError};

fn store() -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(&dir.path().join("t.db")).unwrap();
    (s, dir)
}

#[tokio::test]
async fn the_owner_invites_and_excludes_and_nobody_else_does() {
    let (s, _d) = store();
    let w = s.create_shared("coder", "docs").await.unwrap();
    assert_eq!(w.owner, "coder");
    assert_eq!(w.role_of("coder"), Some(Role::Owner));
    // A name is unique across profiles.
    assert!(matches!(
        s.create_shared("writer", "docs").await,
        Err(StoreError::Conflict(_))
    ));
    s.invite_shared("coder", "docs", "writer", Mode::Ro)
        .await
        .unwrap();
    let w = s
        .invite_shared("coder", "docs", "writer", Mode::Rw)
        .await
        .unwrap();
    assert_eq!(w.members, [("writer".to_string(), Mode::Rw)]);
    assert!(w.role_of("writer").unwrap().can_write());
    // Only the owner invites, excludes, deletes; the owner is never a member.
    assert!(matches!(
        s.invite_shared("writer", "docs", "other", Mode::Ro).await,
        Err(StoreError::Conflict(_))
    ));
    assert!(s.kick_shared("writer", "docs", "writer").await.is_err());
    assert!(s.delete_shared("writer", "docs").await.is_err());
    assert!(s
        .invite_shared("coder", "docs", "coder", Mode::Rw)
        .await
        .is_err());
    // Visible to its members, not to others.
    assert_eq!(s.list_shared_for("writer").await.unwrap().len(), 1);
    assert!(s.list_shared_for("stranger").await.unwrap().is_empty());
    let w = s.kick_shared("coder", "docs", "writer").await.unwrap();
    assert!(w.members.is_empty());
    assert!(s.list_shared_for("writer").await.unwrap().is_empty());
}

#[tokio::test]
async fn names_are_validated() {
    let (s, _d) = store();
    for bad in ["", "A", "a b", "../x", &"a".repeat(33)] {
        assert!(s.create_shared("coder", bad).await.is_err(), "{bad}");
    }
}

#[tokio::test]
async fn deleting_a_workspace_or_a_profile_cleans_everything() {
    let (s, _d) = store();
    s.create_shared("coder", "docs").await.unwrap();
    s.create_shared("coder", "src").await.unwrap();
    s.create_shared("writer", "notes").await.unwrap();
    s.invite_shared("writer", "notes", "coder", Mode::Ro)
        .await
        .unwrap();
    s.invite_shared("coder", "src", "writer", Mode::Rw)
        .await
        .unwrap();
    s.set_session_workspace("sess-1", Some("docs"))
        .await
        .unwrap();
    assert_eq!(
        s.session_workspace("sess-1").await.unwrap().as_deref(),
        Some("docs")
    );
    s.delete_shared("coder", "docs").await.unwrap();
    assert_eq!(s.session_workspace("sess-1").await.unwrap(), None);
    // The profile `coder` goes away: its workspaces too, and it leaves the others.
    let owned = s.forget_profile_shared("coder").await.unwrap();
    assert_eq!(owned, ["src"]);
    assert!(s.get_shared("src").await.unwrap().is_none());
    assert!(s
        .get_shared("notes")
        .await
        .unwrap()
        .unwrap()
        .members
        .is_empty());
    // A session cannot use a workspace that does not exist.
    assert!(s
        .set_session_workspace("sess-1", Some("nope"))
        .await
        .is_err());
}

fn project(name: &str) -> neo_store::NewProject {
    neo_store::NewProject {
        name: name.into(),
        folders: vec![format!("/srv/{name}")],
        primary_path: None,
        icon: None,
        color: None,
    }
}

fn attach(workspace: &str) -> neo_store::ProjectPatch {
    neo_store::ProjectPatch {
        name: None,
        icon: None,
        color: None,
        primary_path: None,
        folders: None,
        workspace: Some(workspace.into()),
    }
}

#[tokio::test]
async fn sharing_a_project_never_gives_its_files_only_an_invitation_does() {
    let (s, _d) = store();
    let w = s.create_shared("coder", "proj").await.unwrap();
    let p = s.create_project("coder", project("Neo")).await.unwrap();
    s.update_project("coder", &p.id, attach("proj"))
        .await
        .unwrap();
    s.set_project_shares("coder", &p.id, vec!["writer".into(), "*".into()])
        .await
        .unwrap();
    // The project is visible to them, its workspace is not theirs.
    assert_eq!(s.shared_role(&w, "writer").await.unwrap(), None);
    assert_eq!(s.shared_role(&w, "other").await.unwrap(), None);
    // An explicit invitation is the only way in, and it keeps its mode.
    let w = s
        .invite_shared("coder", "proj", "writer", Mode::Ro)
        .await
        .unwrap();
    assert_eq!(
        s.shared_role(&w, "writer").await.unwrap(),
        Some(Role::Member(Mode::Ro))
    );
    assert_eq!(s.shared_role(&w, "other").await.unwrap(), None);
}

#[tokio::test]
async fn deleting_a_workspace_detaches_its_projects() {
    let (s, _d) = store();
    s.create_shared("coder", "proj").await.unwrap();
    let p = s.create_project("coder", project("Neo")).await.unwrap();
    s.update_project("coder", &p.id, attach("proj"))
        .await
        .unwrap();
    s.delete_shared("coder", "proj").await.unwrap();
    let after = s.list_projects_visible("coder").await.unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].workspace, None, "no dangling workspace name");
}

#[tokio::test]
async fn deleting_a_workspace_takes_its_managed_projects_with_it() {
    let (s, _d) = store();
    s.create_shared("coder", "proj").await.unwrap();
    let managed = s
        .create_project(
            "coder",
            neo_store::NewProject {
                name: "Géré".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    s.update_project("coder", &managed.id, attach("proj"))
        .await
        .unwrap();
    let hosted = s.create_project("coder", project("Hôte")).await.unwrap();
    s.update_project("coder", &hosted.id, attach("proj"))
        .await
        .unwrap();
    assert!(s
        .get_project("coder", &managed.id)
        .await
        .unwrap()
        .is_managed());
    assert!(!s
        .get_project("coder", &hosted.id)
        .await
        .unwrap()
        .is_managed());
    s.delete_shared("coder", "proj").await.unwrap();
    let left = s.list_projects("coder").await.unwrap();
    assert_eq!(left.len(), 1, "only the project with a host folder stays");
    assert_eq!(left[0].id, hosted.id);
    assert_eq!(left[0].workspace, None);
}
