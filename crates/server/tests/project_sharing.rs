//! Partage de projets entre profils : un projet partagé se VOIT (`projects.tree`,
//! `projects.project_sessions`) et accueille les sessions du profil qui le voit, mais seul son
//! propriétaire le modifie, le partage ou le supprime.

mod support;

use neo_store::profiles::{NewProfile, ProfileRegistry};
use serde_json::{json, Value};
use support::*;

fn make_profile(dir: &std::path::Path, name: &str) {
    ProfileRegistry::new(dir)
        .create(
            NewProfile {
                name: name.into(),
                soul: Some(format!("Persona {name}.")),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
}

fn ok(r: &Value) -> &Value {
    assert!(r.get("error").is_none(), "{r}");
    &r["result"]
}

fn error_of(r: &Value) -> (i64, String) {
    (
        r["error"]["code"]
            .as_i64()
            .unwrap_or_else(|| panic!("no error: {r}")),
        r["error"]["message"].as_str().unwrap_or("").to_owned(),
    )
}

async fn server() -> Srv {
    let dir = tempfile::tempdir().unwrap();
    for p in ["coder", "veille", "ops"] {
        make_profile(dir.path(), p);
    }
    start_in(dir, vec![], |_| {}).await
}

async fn create(c: &mut Client, id: i64, profile: &str, name: &str, folder: &str) -> String {
    let r = call(
        c,
        id,
        "projects.create",
        json!({"name": name, "folders": [folder], "profile": profile}),
    )
    .await;
    ok(&r)["project"]["id"].as_str().unwrap().to_owned()
}

async fn share(c: &mut Client, id: i64, profile: &str, project: &str, with: Value) -> Value {
    call(
        c,
        id,
        "projects.share",
        json!({"id": project, "profiles": with, "profile": profile}),
    )
    .await
}

async fn tree(c: &mut Client, id: i64, profile: &str) -> Value {
    let r = call(c, id, "projects.tree", json!({"profile": profile})).await;
    ok(&r).clone()
}

fn find<'a>(tree: &'a Value, project: &str) -> Option<&'a Value> {
    tree["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == project)
}

#[tokio::test]
async fn a_shared_project_shows_to_the_profiles_it_is_shared_with_and_not_to_others() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    let p = create(&mut c, 1, "coder", "App", "/work/app").await;
    assert!(
        find(&tree(&mut c, 2, "veille").await, &p).is_none(),
        "private at first"
    );

    let r = share(&mut c, 3, "coder", &p, json!(["veille"])).await;
    assert_eq!(ok(&r)["project"]["shared_with"], json!(["veille"]));

    let mine = tree(&mut c, 4, "coder").await;
    let row = find(&mine, &p).unwrap();
    assert_eq!(
        (row["shared"].clone(), row["read_only"].clone()),
        (json!(false), json!(false))
    );
    assert_eq!(
        row["shared_with"],
        json!(["veille"]),
        "the owner sees who it is shared with"
    );

    let theirs = tree(&mut c, 5, "veille").await;
    let row = find(&theirs, &p).expect("shared with veille");
    assert_eq!(row["name"], "App");
    assert_eq!(row["owner_profile"], "coder");
    assert_eq!(
        (row["shared"].clone(), row["read_only"].clone()),
        (json!(true), json!(true))
    );
    assert!(
        row.get("shared_with").is_none(),
        "a viewer does not learn who else has it"
    );
    assert_eq!(row["folders"], json!([{"path": "/work/app"}]));

    assert!(
        find(&tree(&mut c, 6, "ops").await, &p).is_none(),
        "not shared with ops"
    );
}

#[tokio::test]
async fn sharing_with_everyone_reaches_every_profile_and_an_empty_list_stops_it() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    let p = create(&mut c, 1, "coder", "App", "/work/app").await;
    ok(&share(&mut c, 2, "coder", &p, json!(["*"])).await);
    for (i, who) in ["veille", "ops", "default"].into_iter().enumerate() {
        assert!(
            find(&tree(&mut c, 10 + i as i64, who).await, &p).is_some(),
            "{who}"
        );
    }
    let r = share(&mut c, 20, "coder", &p, json!([])).await;
    assert_eq!(ok(&r)["project"]["shared_with"], json!([]));
    assert!(find(&tree(&mut c, 21, "veille").await, &p).is_none());
}

#[tokio::test]
async fn a_viewers_own_sessions_land_in_the_shared_project_and_are_not_shared_back() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    let p = create(&mut c, 1, "coder", "App", "/work/app").await;
    ok(&share(&mut c, 2, "coder", &p, json!(["veille"])).await);
    let r = call(
        &mut c,
        3,
        "session.create",
        json!({"cols": 96, "source": "desktop", "cwd": "/work/app/src", "profile": "veille"}),
    )
    .await;
    ok(&r);
    let theirs = tree(&mut c, 4, "veille").await;
    assert_eq!(
        find(&theirs, &p).unwrap()["session_count"],
        1,
        "veille's session is in the project"
    );
    let owners = tree(&mut c, 5, "coder").await;
    assert_eq!(
        find(&owners, &p).unwrap()["session_count"],
        0,
        "sessions are never shared with the owner"
    );
    // The project page lists the viewer's sessions only.
    let r = call(
        &mut c,
        6,
        "projects.project_sessions",
        json!({"project_id": p, "profile": "veille"}),
    )
    .await;
    assert_eq!(ok(&r)["project"]["shared"], true);
}

#[tokio::test]
async fn only_the_owner_updates_shares_or_deletes() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    let p = create(&mut c, 1, "coder", "App", "/work/app").await;
    ok(&share(&mut c, 2, "coder", &p, json!(["veille"])).await);

    // A profile it is shared with: a clear refusal naming the owner.
    for (i, (method, extra)) in [
        ("projects.update", json!({"name": "Hijack"})),
        ("projects.delete", json!({})),
        ("projects.share", json!({"profiles": ["ops"]})),
    ]
    .into_iter()
    .enumerate()
    {
        let mut params = json!({"id": p, "profile": "veille"});
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let r = call(&mut c, 10 + i as i64, method, params).await;
        let (code, msg) = error_of(&r);
        assert_eq!(code, -32602, "{method}: {r}");
        assert!(
            msg.contains("shared by the profile `coder`"),
            "{method}: {msg}"
        );
    }
    // A profile it is NOT shared with: the project does not exist for it.
    let r = call(
        &mut c,
        20,
        "projects.delete",
        json!({"id": p, "profile": "ops"}),
    )
    .await;
    assert_eq!(error_of(&r), (4084, "project not found".to_owned()));
    let r = share(&mut c, 21, "ops", &p, json!(["*"])).await;
    assert_eq!(error_of(&r).0, 4084);

    // Nothing changed.
    let theirs = tree(&mut c, 22, "coder").await;
    assert_eq!(find(&theirs, &p).unwrap()["name"], "App");
    assert_eq!(find(&theirs, &p).unwrap()["shared_with"], json!(["veille"]));
}

#[tokio::test]
async fn sharing_validates_the_profile_names_and_the_list() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    let p = create(&mut c, 1, "coder", "App", "/work/app").await;
    let r = share(&mut c, 2, "coder", &p, json!(["ghost"])).await;
    let (code, msg) = error_of(&r);
    assert_eq!(code, -32602);
    assert!(msg.contains("`ghost` does not exist"), "{msg}");
    let r = share(&mut c, 3, "coder", &p, json!(["Not A Name!"])).await;
    assert_eq!(error_of(&r).0, -32602);
    let r = call(
        &mut c,
        4,
        "projects.share",
        json!({"id": p, "profile": "coder"}),
    )
    .await;
    assert_eq!(error_of(&r).0, -32602, "the list is required");
    let r = call(
        &mut c,
        5,
        "projects.share",
        json!({"profiles": [], "profile": "coder"}),
    )
    .await;
    assert_eq!(error_of(&r).0, -32602, "the id is required");
    // The owner among the others is ignored, not an error.
    let r = share(&mut c, 6, "coder", &p, json!(["coder", "ops"])).await;
    assert_eq!(ok(&r)["project"]["shared_with"], json!(["ops"]));
}

#[tokio::test]
async fn deleting_a_shared_project_removes_it_for_everyone() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    let p = create(&mut c, 1, "coder", "App", "/work/app").await;
    ok(&share(&mut c, 2, "coder", &p, json!(["*"])).await);
    let r = call(
        &mut c,
        3,
        "projects.delete",
        json!({"id": p, "profile": "coder"}),
    )
    .await;
    ok(&r);
    assert!(find(&tree(&mut c, 4, "veille").await, &p).is_none());
}

// ------------------------------------------------------------------ REST

mod rest {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn send(
        srv: &Srv,
        method: &str,
        uri: &str,
        body: Option<Value>,
        auth: bool,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(uri);
        if auth {
            let t = srv
                .state
                .auth
                .tokens
                .issue(LOGIN, now())
                .await
                .unwrap()
                .access;
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let body = match body {
            Some(b) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(b.to_string())
            }
            None => Body::empty(),
        };
        let resp = neo_server::router(srv.state.clone())
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn owned_project(srv: &Srv) -> String {
        srv.state
            .store
            .create_project(
                "coder",
                neo_store::NewProject {
                    name: "App".into(),
                    folders: vec!["/work/app".into()],
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn the_owner_shares_through_rest_and_the_list_follows() {
        let srv = server().await;
        let id = owned_project(&srv).await;
        let (st, v) = send(
            &srv,
            "PUT",
            &format!("/api/projects/{id}/shares"),
            Some(json!({"profiles": ["veille", "ops"], "profile": "coder"})),
            true,
        )
        .await;
        assert_eq!(
            (st, v["shared_with"].clone()),
            (StatusCode::OK, json!(["ops", "veille"])),
            "{v}"
        );
        assert_eq!(v["owner_profile"], "coder");

        let (_, mine) = send(&srv, "GET", "/api/projects?profile=coder", None, true).await;
        assert_eq!(mine["projects"][0]["shared_with"], json!(["ops", "veille"]));
        assert_eq!(mine["projects"][0]["shared"], false);
        let (_, theirs) = send(&srv, "GET", "/api/projects?profile=veille", None, true).await;
        let row = &theirs["projects"][0];
        assert_eq!(
            (
                row["id"].clone(),
                row["shared"].clone(),
                row["read_only"].clone()
            ),
            (json!(id), json!(true), json!(true))
        );
        assert!(row.get("shared_with").is_none());
        let (_, other) = send(&srv, "GET", "/api/projects?profile=default", None, true).await;
        assert!(
            other["projects"].as_array().unwrap().is_empty(),
            "not shared with default"
        );

        let (_, mine) = send(
            &srv,
            "GET",
            &format!("/api/projects/{id}/shares?profile=coder"),
            None,
            true,
        )
        .await;
        assert_eq!(mine["shared_with"], json!(["ops", "veille"]));
        let (_, theirs) = send(
            &srv,
            "GET",
            &format!("/api/projects/{id}/shares?profile=veille"),
            None,
            true,
        )
        .await;
        assert_eq!(
            theirs,
            json!({"id": id, "owner_profile": "coder"}),
            "a viewer never learns who else has it"
        );
    }

    #[tokio::test]
    async fn only_the_owner_may_share_and_unseen_projects_do_not_exist() {
        let srv = server().await;
        let id = owned_project(&srv).await;
        srv.state
            .store
            .set_project_shares("coder", &id, vec!["veille".into()])
            .await
            .unwrap();
        let uri = format!("/api/projects/{id}/shares");
        let (st, v) = send(
            &srv,
            "PUT",
            &uri,
            Some(json!({"profiles": ["*"], "profile": "veille"})),
            true,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
        let (st, _) = send(
            &srv,
            "PUT",
            &uri,
            Some(json!({"profiles": ["*"], "profile": "ops"})),
            true,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, _) = send(&srv, "GET", &format!("{uri}?profile=ops"), None, true).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        // Unchanged.
        let p = srv
            .state
            .store
            .get_project_visible("coder", &id)
            .await
            .unwrap();
        assert_eq!(p.shared_with, ["veille"]);
    }

    #[tokio::test]
    async fn rest_sharing_validates_its_input_and_needs_a_login() {
        let srv = server().await;
        let id = owned_project(&srv).await;
        let uri = format!("/api/projects/{id}/shares");
        for (body, want) in [
            (
                json!({"profiles": ["ghost"], "profile": "coder"}),
                StatusCode::BAD_REQUEST,
            ),
            (
                json!({"profiles": [5], "profile": "coder"}),
                StatusCode::BAD_REQUEST,
            ),
            (json!({"profile": "coder"}), StatusCode::BAD_REQUEST),
            (json!(["x"]), StatusCode::BAD_REQUEST),
            (
                json!({"profiles": [], "profile": "ghost"}),
                StatusCode::NOT_FOUND,
            ),
        ] {
            let (st, v) = send(&srv, "PUT", &uri, Some(body.clone()), true).await;
            assert_eq!(st, want, "{body}: {v}");
        }
        for (m, u) in [
            ("GET", "/api/projects".to_owned()),
            ("GET", uri.clone()),
            ("PUT", uri.clone()),
        ] {
            let (st, _) = send(
                &srv,
                m,
                &u,
                if m == "PUT" {
                    Some(json!({"profiles": []}))
                } else {
                    None
                },
                false,
            )
            .await;
            assert_eq!(st, StatusCode::UNAUTHORIZED, "{m} {u}");
        }
    }
}
