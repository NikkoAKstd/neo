//! `artifact` de bout en bout : un faux modèle crée, corrige et relit un artefact de sa session, sans carte
//! d'accord ; la WebUI le liste, le lit (version par version), le modifie, le renomme et le supprime par
//! `/api/artifacts`.
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

fn results(frames: &[Value]) -> Vec<Value> {
    frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .map(|f| {
            let r = &f["params"]["payload"]["result"];
            match r["output"].as_str().filter(|o| !o.is_empty()) {
                Some(o) => serde_json::from_str(o).unwrap_or_else(|_| json!({"raw": o})),
                None => json!({"raw": r["error"].as_str().unwrap_or_default()}),
            }
        })
        .collect()
}

async fn api(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    if body.is_some() {
        req = req.header(header::CONTENT_TYPE, "application/json");
    }
    let resp = router(srv.state.clone())
        .oneshot(
            req.body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn the_agent_creates_and_revises_an_artifact_the_app_then_edits() {
    // L'identifiant n'est connu qu'après la création : le modèle scripté relit la liste pour le trouver.
    let srv = start(vec![(
        "go",
        vec![
            tool_call(
                "t1",
                "artifact",
                json!({"action": "create", "title": "Rapport", "kind": "markdown", "content": "# Titre\n\nbrouillon"}),
            ),
            tool_call("t2", "artifact", json!({"action": "list"})),
            tool_call("t3", "artifact", json!({"action": "create", "title": "x", "kind": "pdf", "content": "x"})),
            tool_call("t4", "artifact", json!({"action": "edit", "id": "art_0000000000000000", "old_text": "a", "new_text": "b"})),
            text("done"),
        ],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    assert!(
        !frames.iter().any(|f| is_event(f, "approval.request")),
        "no card"
    );
    let r = results(&frames);
    assert_eq!(r[0]["artifact"]["version"], 1, "{r:?}");
    assert_eq!(r[0]["artifact"]["kind"], "markdown");
    let id = r[0]["artifact"]["id"].as_str().unwrap().to_owned();
    assert_eq!(r[1]["artifacts"][0]["id"], id.as_str());
    assert!(
        r[2]["raw"]
            .as_str()
            .unwrap()
            .contains("kind must be one of"),
        "{r:?}"
    );
    assert!(
        r[3]["raw"].as_str().unwrap().contains("no artifact"),
        "{r:?}"
    );

    // Rattaché à la session, au profil et au login de la session.
    let a = srv.state.store.artifact_get(&id).await.unwrap();
    assert_eq!(a.session_id.as_deref(), Some(stored.as_str()));

    // Une correction ciblée par l'outil, comme le ferait un second tour.
    srv.state
        .store
        .artifact_write(&id, "# Titre\n\nfinal", "", "agent")
        .await
        .unwrap();

    let (st, list) = api(
        &srv,
        "GET",
        &format!("/api/artifacts?session={stored}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list["artifacts"].as_array().unwrap().len(), 1);
    let (_, one) = api(&srv, "GET", &format!("/api/artifacts/{id}"), None).await;
    assert_eq!(one["version"]["content"], "# Titre\n\nfinal");
    let (_, v1) = api(&srv, "GET", &format!("/api/artifacts/{id}?version=1"), None).await;
    assert_eq!(v1["version"]["content"], "# Titre\n\nbrouillon");

    let (st, put) = api(
        &srv,
        "PUT",
        &format!("/api/artifacts/{id}/content"),
        Some(json!({"content": "# À moi"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{put}");
    assert_eq!(put["artifact"]["version"], 3);
    let (_, hist) = api(&srv, "GET", &format!("/api/artifacts/{id}/versions"), None).await;
    assert_eq!(hist["versions"][0]["author"], "user");
    assert_eq!(hist["versions"].as_array().unwrap().len(), 3);

    let (_, ren) = api(
        &srv,
        "PATCH",
        &format!("/api/artifacts/{id}"),
        Some(json!({"title": "Rapport final"})),
    )
    .await;
    assert_eq!(ren["artifact"]["title"], "Rapport final");

    let (st, _) = api(&srv, "GET", "/api/artifacts?kind=pdf", None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = api(&srv, "GET", "/api/artifacts/../etc", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, _) = api(&srv, "DELETE", &format!("/api/artifacts/{id}"), None).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = api(&srv, "GET", &format!("/api/artifacts/{id}"), None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

fn ctx(session: &str) -> neo_core::ToolCtx {
    neo_core::ToolCtx {
        session_id: session.to_owned(),
        call_id: "c1".into(),
        cancel: tokio_util::sync::CancellationToken::new(),
        progress: tokio::sync::mpsc::channel(8).0,
        host: None,
    }
}

#[tokio::test]
async fn the_tool_edits_an_exact_passage_and_keeps_to_its_own_artifacts() {
    use neo_core::Tool;
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_rt, stored) = create(&mut c).await;
    let store = &srv.state.store;
    let a = store
        .artifact_create(neo_store::NewArtifact {
            profile: "default".into(),
            owner: store
                .session_owner(&neo_store::SessionId(stored.clone()))
                .await
                .unwrap(),
            session_id: Some(stored.clone()),
            title: "Page".into(),
            kind: "html".into(),
            content: "<p>un</p><p>un</p><p>deux</p>".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let tool = neo_server::agent_tools::artifact::ArtifactTool::new(store.clone());
    let edit = |old: &str, new: &str| json!({"action": "edit", "id": a.id, "old_text": old, "new_text": new});

    let twice = tool
        .call(ctx(&stored), edit("<p>un</p>", "x"))
        .await
        .unwrap_err();
    assert!(twice.contains("2 times"), "{twice}");
    let missing = tool
        .call(ctx(&stored), edit("<p>trois</p>", "x"))
        .await
        .unwrap_err();
    assert!(missing.contains("not found"), "{missing}");
    let ok = tool
        .call(ctx(&stored), edit("<p>deux</p>", "<p>2</p>"))
        .await
        .unwrap();
    let ok: Value = serde_json::from_str(&ok.content).unwrap();
    assert_eq!(ok["artifact"]["version"], 2);
    assert_eq!(
        store.artifact_version(&a.id, None).await.unwrap().content,
        "<p>un</p><p>un</p><p>2</p>"
    );

    let read = tool
        .call(
            ctx(&stored),
            json!({"action": "read", "id": a.id, "version": 1}),
        )
        .await
        .unwrap();
    assert!(read.content.contains("<p>deux</p>"));

    // Un artefact d'un autre profil n'existe pas pour cette conversation.
    let other = store
        .artifact_create(neo_store::NewArtifact {
            profile: "ops".into(),
            title: "Autre".into(),
            kind: "text".into(),
            content: "secret".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let denied = tool
        .call(ctx(&stored), json!({"action": "read", "id": other.id}))
        .await
        .unwrap_err();
    assert!(denied.contains("no artifact"), "{denied}");
}

#[tokio::test]
async fn folders_projects_and_bulk_actions_over_rest() {
    let srv = start(vec![]).await;
    let store = &srv.state.store;
    let mk = |title: &str| neo_store::NewArtifact {
        profile: "default".into(),
        title: title.into(),
        kind: "text".into(),
        content: "x".into(),
        ..Default::default()
    };
    let a = store.artifact_create(mk("A")).await.unwrap();
    let b = store.artifact_create(mk("B")).await.unwrap();
    let c = store.artifact_create(mk("C")).await.unwrap();

    // Folders: create, refuse a duplicate and a blank, rename.
    let (s, r) = api(
        &srv,
        "POST",
        "/api/artifact-folders",
        Some(json!({"name": "Clients"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let fid = r["folder"]["id"].as_str().unwrap().to_owned();
    let (s, _) = api(
        &srv,
        "POST",
        "/api/artifact-folders",
        Some(json!({"name": "clients"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = api(
        &srv,
        "POST",
        "/api/artifact-folders",
        Some(json!({"name": " "})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, r) = api(
        &srv,
        "PATCH",
        &format!("/api/artifact-folders/{fid}"),
        Some(json!({"name": "Prospects"})),
    )
    .await;
    assert_eq!(
        (s, r["folder"]["name"].as_str()),
        (StatusCode::OK, Some("Prospects"))
    );

    // PATCH moves, and an unknown folder or project is a 404.
    let (s, r) = api(
        &srv,
        "PATCH",
        &format!("/api/artifacts/{}", a.id),
        Some(json!({"folder_id": fid})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(r["artifact"]["folder_id"], fid);
    let (s, _) = api(
        &srv,
        "PATCH",
        &format!("/api/artifacts/{}", a.id),
        Some(json!({"folder_id": "afd_0000000000000000"})),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = api(
        &srv,
        "PATCH",
        &format!("/api/artifacts/{}", a.id),
        Some(json!({"project_id": "p_nope"})),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = api(
        &srv,
        "PATCH",
        &format!("/api/artifacts/{}", a.id),
        Some(json!({})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // A project attaches, filters, and survives being renamed along with the artifact.
    let p = store
        .create_project(
            "default",
            neo_store::NewProject {
                name: "Site".into(),
                folders: vec!["/work/site".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let (s, r) = api(
        &srv,
        "PATCH",
        &format!("/api/artifacts/{}", b.id),
        Some(json!({"project_id": p.id, "title": "B2"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(
        (
            r["artifact"]["project_id"].as_str(),
            r["artifact"]["title"].as_str()
        ),
        (Some(p.id.as_str()), Some("B2"))
    );
    let ids = |r: &Value| {
        r["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let (_, r) = api(
        &srv,
        "GET",
        &format!("/api/artifacts?project={}", p.id),
        None,
    )
    .await;
    assert_eq!(ids(&r), std::slice::from_ref(&b.id));
    let (_, r) = api(&srv, "GET", "/api/artifacts?folder=none&project=none", None).await;
    assert_eq!(ids(&r), std::slice::from_ref(&c.id));
    let (_, r) = api(&srv, "GET", "/api/artifact-folders", None).await;
    assert_eq!(r["folders"][0]["count"], 1);

    // Bulk: move two (one unknown is skipped), then delete.
    let (s, r) = api(&srv, "POST", "/api/artifacts/bulk", Some(json!({"ids": [b.id, c.id, "art_ffffffffffffffff"], "action": "move", "folder_id": fid}))).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(
        (r["done"].as_u64(), r["skipped"].as_u64()),
        (Some(2), Some(1))
    );
    let (_, r) = api(&srv, "GET", &format!("/api/artifacts?folder={fid}"), None).await;
    assert_eq!(ids(&r).len(), 3);
    for body in [
        json!({"ids": [], "action": "delete"}),
        json!({"ids": ["x"], "action": "boom"}),
        json!({"ids": ["x"], "action": "move"}),
    ] {
        let (s, _) = api(&srv, "POST", "/api/artifacts/bulk", Some(body)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }
    let (s, r) = api(
        &srv,
        "POST",
        "/api/artifacts/bulk",
        Some(json!({"ids": [a.id, b.id], "action": "delete"})),
    )
    .await;
    assert_eq!((s, r["done"].as_u64()), (StatusCode::OK, Some(2)));
    let (_, r) = api(&srv, "GET", "/api/artifacts", None).await;
    assert_eq!(ids(&r), std::slice::from_ref(&c.id));

    // Deleting the folder keeps its artifact, back at the root.
    let (s, _) = api(
        &srv,
        "DELETE",
        &format!("/api/artifact-folders/{fid}"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(store.artifact_get(&c.id).await.unwrap().folder_id, None);
    let (s, _) = api(
        &srv,
        "DELETE",
        &format!("/api/artifact-folders/{fid}"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_artifact_made_in_a_project_folder_joins_that_project() {
    use neo_core::Tool;
    let srv = start(vec![]).await;
    let store = &srv.state.store;
    let p = store
        .create_project(
            "default",
            neo_store::NewProject {
                name: "Site".into(),
                folders: vec!["/work/site".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let mk = |cwd: &str| neo_store::NewSession {
        model: "m".into(),
        system_prompt: "s".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: Some(cwd.into()),
    };
    let inside = store.create_session(mk("/work/site/src")).await.unwrap();
    let outside = store.create_session(mk("/work/site2")).await.unwrap();
    let tool = neo_server::agent_tools::artifact::ArtifactTool::new(store.clone());
    let create = |sid: &str| json!({"action": "create", "title": "T", "kind": "text", "content": "x", "session": sid});
    for (sid, want) in [(&inside.id.0, Some(p.id.as_str())), (&outside.id.0, None)] {
        let out = tool.call(ctx(sid), create(sid)).await.unwrap();
        let out: Value = serde_json::from_str(&out.content).unwrap();
        let a = store
            .artifact_get(out["artifact"]["id"].as_str().unwrap())
            .await
            .unwrap();
        assert_eq!(a.project_id.as_deref(), want, "{sid}");
    }
}
