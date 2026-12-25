//! Artefacts : création, versions, liste filtrée, renommage, suppression, rattachement à la session.

use neo_store::{
    valid_artifact_id, ArtifactQuery, NewArtifact, NewSession, SessionId, Store, StoreError,
    WriteOpts, MAX_ARTIFACT_BYTES,
};

fn open() -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    (store, dir)
}

fn session() -> NewSession {
    NewSession {
        model: "m".into(),
        system_prompt: "sys".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    }
}

fn art(session: Option<&str>, title: &str, kind: &str, content: &str) -> NewArtifact {
    NewArtifact {
        profile: "default".into(),
        owner: Some("alice@example.com".into()),
        session_id: session.map(str::to_owned),
        title: title.into(),
        kind: kind.into(),
        language: String::new(),
        content: content.into(),
    }
}

#[tokio::test]
async fn versions_grow_and_identical_content_is_not_a_new_version() {
    let (store, _d) = open();
    let s = store.create_session(session()).await.unwrap();
    let a = store
        .artifact_create(art(Some(&s.id.0), "  Rapport\n ", "markdown", "# v1"))
        .await
        .unwrap();
    assert!(valid_artifact_id(&a.id), "{}", a.id);
    assert_eq!((a.title.as_str(), a.version, a.size), ("Rapport", 1, 4));
    assert_eq!(a.session_id.as_deref(), Some(s.id.0.as_str()));

    let b = store
        .artifact_write(&a.id, "# v2", "titre", "agent")
        .await
        .unwrap();
    assert_eq!(b.version, 2);
    let same = store
        .artifact_write(&a.id, "# v2", "", "user")
        .await
        .unwrap();
    assert_eq!(same.version, 2);
    let c = store
        .artifact_write(&a.id, "# v3", "", "user")
        .await
        .unwrap();
    assert_eq!(c.version, 3);

    let last = store.artifact_version(&a.id, None).await.unwrap();
    assert_eq!(
        (last.content.as_str(), last.author.as_str()),
        ("# v3", "user")
    );
    let first = store.artifact_version(&a.id, Some(1)).await.unwrap();
    assert_eq!(first.content, "# v1");
    let hist = store.artifact_versions(&a.id).await.unwrap();
    assert_eq!(
        hist.iter().map(|v| v.version).collect::<Vec<_>>(),
        vec![3, 2, 1]
    );
    assert_eq!(hist[1].note, "titre");
}

#[tokio::test]
async fn invalid_input_is_refused() {
    let (store, _d) = open();
    assert!(matches!(
        store.artifact_create(art(None, "x", "pdf", "")).await,
        Err(StoreError::InvalidContent(_))
    ));
    assert!(matches!(
        store.artifact_create(art(None, " \n", "text", "")).await,
        Err(StoreError::InvalidContent(_))
    ));
    let big = "a".repeat(MAX_ARTIFACT_BYTES + 1);
    assert!(matches!(
        store.artifact_create(art(None, "x", "text", &big)).await,
        Err(StoreError::TooLarge { .. })
    ));
    assert!(matches!(
        store.artifact_get("art_0000000000000000").await,
        Err(StoreError::NotFound(_))
    ));
    // Une session inconnue : l'artefact est créé sans conversation.
    let a = store
        .artifact_create(art(Some("nope"), "x", "text", "t"))
        .await
        .unwrap();
    assert_eq!(a.session_id, None);
}

#[tokio::test]
async fn list_filters_rename_delete_and_session_removal() {
    let (store, _d) = open();
    let s = store.create_session(session()).await.unwrap();
    let a = store
        .artifact_create(art(Some(&s.id.0), "Page d'accueil", "html", "<p>"))
        .await
        .unwrap();
    let mut other = art(None, "Logo 100%", "svg", "<svg/>");
    other.owner = Some("bob@example.com".into());
    let b = store.artifact_create(other).await.unwrap();
    let mut server = art(None, "Notes", "markdown", "n");
    server.owner = None;
    server.profile = "ops".into();
    store.artifact_create(server).await.unwrap();

    let all = store
        .artifact_list(ArtifactQuery {
            limit: 50,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(all.len(), 3);
    let alice = store
        .artifact_list(ArtifactQuery {
            owner: Some("ALICE@example.com".into()),
            limit: 50,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(alice.len(), 2, "her own and the one without owner");
    let by_kind = store
        .artifact_list(ArtifactQuery {
            kind: Some("svg".into()),
            limit: 50,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(by_kind[0].id, b.id);
    let text = store
        .artifact_list(ArtifactQuery {
            text: Some("100%".into()),
            limit: 50,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(text.len(), 1);
    let in_session = store
        .artifact_list(ArtifactQuery {
            session_id: Some(s.id.0.clone()),
            limit: 50,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(in_session.len(), 1);
    let ops = store
        .artifact_list(ArtifactQuery {
            profile: Some("ops".into()),
            limit: 50,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(ops.len(), 1);

    let r = store.artifact_rename(&a.id, "Accueil").await.unwrap();
    assert_eq!(r.title, "Accueil");

    // La conversation supprimée, l'artefact reste.
    store
        .delete_session(&SessionId(s.id.0.clone()))
        .await
        .unwrap();
    assert_eq!(store.artifact_get(&a.id).await.unwrap().session_id, None);

    assert!(store.artifact_delete(&a.id).await.unwrap());
    assert!(!store.artifact_delete(&a.id).await.unwrap());
    assert!(store.artifact_versions(&a.id).await.is_err());
}

#[tokio::test]
async fn purging_a_user_removes_their_artifacts() {
    let (store, _d) = open();
    let a = store
        .artifact_create(art(None, "x", "text", "t"))
        .await
        .unwrap();
    store.purge_user("Alice@example.com").await.unwrap();
    assert!(store.artifact_get(&a.id).await.is_err());
}

#[tokio::test]
async fn video_and_image_artifacts_point_to_a_workspace_file_and_are_never_rewritten() {
    let (store, _d) = open();
    let a = store
        .artifact_create(art(
            None,
            "Un renard",
            "video",
            "/workspace/s1/videos/fox.mp4",
        ))
        .await
        .unwrap();
    assert_eq!(a.kind, "video");
    let i = store
        .artifact_create(art(
            None,
            "Un dessin",
            "image",
            "/workspace/s1/images/a.png",
        ))
        .await
        .unwrap();
    assert_eq!(i.kind, "image");
    for bad in [
        "",
        "videos/fox.mp4",
        "/etc/passwd",
        "/workspace/s1/../../etc/passwd",
        "/workspace/s1",
        "/workspace/s1/videos/a\\b.mp4",
        "/workspace/s1/videos/a\nb.mp4",
        "/workspace//videos/a.mp4",
    ] {
        assert!(
            matches!(
                store.artifact_create(art(None, "x", "video", bad)).await,
                Err(StoreError::InvalidContent(_))
            ),
            "{bad:?}"
        );
    }
    assert!(matches!(
        store
            .artifact_write(&a.id, "/workspace/s1/videos/other.mp4", "", "user")
            .await,
        Err(StoreError::InvalidContent(_))
    ));
    // Listed with the others, and filterable by kind.
    let list = store
        .artifact_list(ArtifactQuery {
            kind: Some("video".into()),
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(list.len(), 1);
}

#[tokio::test]
async fn folders_and_projects_place_filter_and_detach() {
    use neo_store::{ArtifactPlacement, NewProject, NONE_FILTER};
    let (store, _d) = open();
    let a = store
        .artifact_create(art(None, "A", "markdown", "a"))
        .await
        .unwrap();
    let b = store
        .artifact_create(art(None, "B", "markdown", "b"))
        .await
        .unwrap();
    assert_eq!((a.folder_id.clone(), a.project_id.clone()), (None, None));

    let f = store
        .artifact_folder_create("default", Some("alice@example.com"), "  Clients \n")
        .await
        .unwrap();
    assert_eq!(f.name, "Clients");
    // The same name, in any case, is refused for the same owner; another profile may reuse it.
    assert!(store
        .artifact_folder_create("default", Some("ALICE@example.com"), "clients")
        .await
        .is_err());
    assert!(store
        .artifact_folder_create("work", Some("alice@example.com"), "clients")
        .await
        .is_ok());
    assert!(store
        .artifact_folder_create("default", None, "   ")
        .await
        .is_err());

    let project = store
        .create_project(
            "default",
            NewProject {
                name: "Site".into(),
                folders: vec!["/work/site".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let moved = store
        .artifact_place(
            &a.id,
            ArtifactPlacement {
                folder_id: Some(Some(f.id.clone())),
                project_id: Some(Some(project.id.clone())),
            },
        )
        .await
        .unwrap();
    assert_eq!(moved.folder_id.as_deref(), Some(f.id.as_str()));
    assert_eq!(moved.project_id.as_deref(), Some(project.id.as_str()));
    assert_eq!(moved.updated_at, a.updated_at, "moving is not editing");
    // `None` leaves a field alone.
    let kept = store
        .artifact_place(
            &a.id,
            ArtifactPlacement {
                folder_id: None,
                project_id: Some(None),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (kept.folder_id.as_deref(), kept.project_id.as_deref()),
        (Some(f.id.as_str()), None)
    );
    // A folder of another profile, or an unknown project, is not found.
    let other = store
        .artifact_folder_create("work", None, "Autre")
        .await
        .unwrap();
    assert!(matches!(
        store
            .artifact_place(
                &a.id,
                ArtifactPlacement {
                    folder_id: Some(Some(other.id)),
                    project_id: None
                }
            )
            .await,
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        store
            .artifact_place(
                &a.id,
                ArtifactPlacement {
                    folder_id: None,
                    project_id: Some(Some("p_nope".into()))
                }
            )
            .await,
        Err(StoreError::NotFound(_))
    ));

    let q = |folder: Option<&str>, project: Option<&str>| ArtifactQuery {
        folder_id: folder.map(str::to_owned),
        project_id: project.map(str::to_owned),
        limit: 50,
        ..Default::default()
    };
    let ids = |v: Vec<neo_store::Artifact>| v.into_iter().map(|a| a.id).collect::<Vec<_>>();
    assert_eq!(
        ids(store.artifact_list(q(Some(&f.id), None)).await.unwrap()),
        std::slice::from_ref(&a.id)
    );
    assert_eq!(
        ids(store
            .artifact_list(q(Some(NONE_FILTER), None))
            .await
            .unwrap()),
        std::slice::from_ref(&b.id)
    );
    assert_eq!(
        store
            .artifact_list(q(None, Some(NONE_FILTER)))
            .await
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        store
            .artifact_folders("default", Some("alice@example.com"))
            .await
            .unwrap()[0]
            .count,
        1
    );

    // Deleting a folder detaches its artifacts; they are never deleted.
    assert!(store.artifact_folder_delete(&f.id).await.unwrap());
    assert_eq!(store.artifact_get(&a.id).await.unwrap().folder_id, None);
    // Deleting a project detaches too.
    store
        .artifact_place(
            &b.id,
            ArtifactPlacement {
                folder_id: None,
                project_id: Some(Some(project.id.clone())),
            },
        )
        .await
        .unwrap();
    store.delete_project("default", &project.id).await.unwrap();
    assert_eq!(store.artifact_get(&b.id).await.unwrap().project_id, None);
}

const DIAGRAM: &str = r#"<mxfile><diagram id="d" name="Page-1"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/></root></mxGraphModel></diagram></mxfile>"#;

#[tokio::test]
async fn a_diagram_must_be_well_formed_drawio_xml_without_doctype() {
    let (store, _d) = open();
    let ok = store
        .artifact_create(art(None, "Schéma", "diagram", DIAGRAM))
        .await
        .unwrap();
    assert_eq!(ok.kind, "diagram");
    assert_eq!(ok.editable_by, "owner");
    // A bare mxGraphModel is accepted too (draw.io opens both).
    store
        .artifact_create(art(
            None,
            "b",
            "diagram",
            "<mxGraphModel><root/></mxGraphModel>",
        ))
        .await
        .unwrap();
    for bad in [
        "",
        "plain text",
        "<html><body/></html>",
        "<mxfile><diagram></mxfile>",
        // Attributes glued together, unquoted or with a bare `<`: draw.io refuses to open the file.
        r#"<mxfile><diagram a="1"b="2"/></mxfile>"#,
        r#"<mxfile><diagram a=1/></mxfile>"#,
        r#"<mxfile><diagram a="x<y"/></mxfile>"#,
        r#"<mxfile><diagram a="1" a="2"/></mxfile>"#,
        "<mxfile/><mxfile/>",
        "<!DOCTYPE mxfile [<!ENTITY x \"y\">]><mxfile/>",
        "<mxfile>",
    ] {
        let e = store
            .artifact_create(art(None, "x", "diagram", bad))
            .await
            .unwrap_err();
        assert!(matches!(e, StoreError::InvalidContent(_)), "{bad:?}: {e:?}");
    }
    // A later write is judged the same way.
    let e = store
        .artifact_write(&ok.id, "<svg/>", "", "agent")
        .await
        .unwrap_err();
    assert!(matches!(e, StoreError::InvalidContent(_)));
}

#[tokio::test]
async fn studio_writes_merge_and_stale_ones_conflict() {
    let (store, _d) = open();
    let a = store
        .artifact_create(art(None, "t", "markdown", "v1"))
        .await
        .unwrap();
    let studio = |base| WriteOpts {
        base_version: base,
        studio: true,
        preview: None,
    };
    // First studio write: a new version (2); the next ones merge into it.
    let b = store
        .artifact_write_with(&a.id, "v2", "", "user", studio(Some(1)))
        .await
        .unwrap();
    assert_eq!(b.version, 2);
    let c = store
        .artifact_write_with(&a.id, "v3", "", "user", studio(Some(2)))
        .await
        .unwrap();
    assert_eq!(c.version, 2, "merged into the studio version");
    assert_eq!(
        store.artifact_version(&a.id, None).await.unwrap().content,
        "v3"
    );
    assert_eq!(store.artifact_versions(&a.id).await.unwrap().len(), 2);
    // The agent writes: a new version, and the studio no longer merges into the old one.
    let d = store
        .artifact_write(&a.id, "v4", "", "agent")
        .await
        .unwrap();
    assert_eq!(d.version, 3);
    // A stale base version is a conflict and writes nothing.
    let e = store
        .artifact_write_with(&a.id, "mine", "", "user", studio(Some(2)))
        .await
        .unwrap_err();
    assert!(matches!(e, StoreError::Conflict(_)), "{e:?}");
    assert_eq!(store.artifact_get(&a.id).await.unwrap().version, 3);
    // After the agent's version, the studio starts a new one.
    let f = store
        .artifact_write_with(&a.id, "mine", "", "user", studio(Some(3)))
        .await
        .unwrap();
    assert_eq!(f.version, 4);
    // A write that is not from the studio never merges.
    let g = store
        .artifact_write(&a.id, "plain", "", "user")
        .await
        .unwrap();
    assert_eq!(g.version, 5);
}

#[tokio::test]
async fn editable_by_and_previews() {
    let (store, _d) = open();
    let a = store
        .artifact_create(art(None, "t", "diagram", DIAGRAM))
        .await
        .unwrap();
    let b = store.artifact_set_editable(&a.id, "anyone").await.unwrap();
    assert_eq!(b.editable_by, "anyone");
    assert!(matches!(
        store.artifact_set_editable(&a.id, "everybody").await,
        Err(StoreError::InvalidContent(_))
    ));
    assert!(matches!(
        store
            .artifact_set_editable("art_0000000000000000", "owner")
            .await,
        Err(StoreError::NotFound(_))
    ));

    assert_eq!(store.artifact_preview(&a.id).await.unwrap(), None);
    store
        .artifact_set_preview(&a.id, 1, "iVBORw0KGgo=")
        .await
        .unwrap();
    assert_eq!(
        store.artifact_preview(&a.id).await.unwrap().as_deref(),
        Some("iVBORw0KGgo=")
    );
    // Not base64, too big, or for a version that is no longer current.
    assert!(store
        .artifact_set_preview(&a.id, 1, "<script>")
        .await
        .is_err());
    assert!(store
        .artifact_set_preview(&a.id, 1, &"A".repeat(800 * 1024))
        .await
        .is_err());
    let next = DIAGRAM.replace("Page-1", "Page-2");
    store
        .artifact_write(&a.id, &next, "", "agent")
        .await
        .unwrap();
    assert!(matches!(
        store.artifact_set_preview(&a.id, 1, "AAAA").await,
        Err(StoreError::Conflict(_))
    ));
    // A new version has no preview until one is given.
    assert_eq!(store.artifact_preview(&a.id).await.unwrap(), None);
}

#[tokio::test]
async fn mermaid_and_excalidraw_artifacts_are_judged_by_their_format() {
    let (store, _d) = open();
    store
        .artifact_create(art(None, "m", "mermaid", "graph TD; A-->B"))
        .await
        .unwrap();
    let scene = r#"{"type":"excalidraw","version":2,"elements":[{"type":"rectangle","id":"a","x":0,"y":0},{"type":"arrow","id":"b","x":0,"y":0,"points":[[0,0],[10,0]]},{"type":"text","id":"c","x":0,"y":0,"text":"t"}],"appState":{},"files":{}}"#;
    let x = store
        .artifact_create(art(None, "x", "excalidraw", scene))
        .await
        .unwrap();
    assert_eq!(x.kind, "excalidraw");
    for (kind, bad) in [
        ("mermaid", "  \n"),
        ("excalidraw", "not json"),
        ("excalidraw", r#"{"type":"other","elements":[]}"#),
        ("excalidraw", r#"{"type":"excalidraw"}"#),
        // Without coordinates the canvas computes NaN and shows nothing at all.
        (
            "excalidraw",
            r#"{"type":"excalidraw","elements":[{"type":"rectangle","id":"a"}]}"#,
        ),
        (
            "excalidraw",
            r#"{"type":"excalidraw","elements":[{"type":"line","id":"a","x":0,"y":0,"x2":9,"y2":9}]}"#,
        ),
        // A label written on a shape is ignored: it has to be a `text` element of its own.
        (
            "excalidraw",
            r#"{"type":"excalidraw","elements":[{"type":"rectangle","id":"a","x":0,"y":0,"text":"Base"}]}"#,
        ),
        // Excalidraw drops an unknown element type without a word: the scene would open empty.
        (
            "excalidraw",
            r#"{"type":"excalidraw","elements":[{"type":"rect","id":"a"}]}"#,
        ),
        ("excalidraw", "[]"),
    ] {
        let e = store
            .artifact_create(art(None, "b", kind, bad))
            .await
            .unwrap_err();
        assert!(
            matches!(e, StoreError::InvalidContent(_)),
            "{kind} {bad:?}: {e:?}"
        );
    }
}

#[tokio::test]
async fn the_studio_can_point_a_media_artifact_to_a_new_file_of_the_same_workspace() {
    let (store, _d) = open();
    let i = store
        .artifact_create(art(None, "Photo", "image", "/workspace/s1/images/a.png"))
        .await
        .unwrap();
    let studio = |base| WriteOpts {
        base_version: Some(base),
        studio: true,
        preview: None,
    };
    let v2 = store
        .artifact_write_with(
            &i.id,
            "/workspace/s1/images/a-edit-1.png",
            "",
            "user",
            studio(1),
        )
        .await
        .unwrap();
    assert_eq!(v2.version, 2);
    // Each save is its own version (and file): Studio writes are never merged for a media artifact.
    let v3 = store
        .artifact_write_with(
            &i.id,
            "/workspace/s1/images/a-edit-2.png",
            "",
            "user",
            studio(2),
        )
        .await
        .unwrap();
    assert_eq!(v3.version, 3);
    // Another workspace, an unsafe path, an agent, or a write without the Studio flag: refused.
    for (path, author, flag) in [
        ("/workspace/s2/images/a.png", "user", true),
        ("/workspace/s1/../s2/a.png", "user", true),
        ("/etc/passwd", "user", true),
        ("/workspace/s1/images/b.png", "agent", true),
        ("/workspace/s1/images/b.png", "user", false),
    ] {
        let e = store
            .artifact_write_with(
                &i.id,
                path,
                "",
                author,
                WriteOpts {
                    base_version: Some(3),
                    studio: flag,
                    preview: None,
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(e, StoreError::InvalidContent(_)),
            "{path} {author}: {e:?}"
        );
    }
    // A stale base is still a conflict.
    let e = store
        .artifact_write_with(&i.id, "/workspace/s1/images/c.png", "", "user", studio(1))
        .await
        .unwrap_err();
    assert!(matches!(e, StoreError::Conflict(_)), "{e:?}");
}
