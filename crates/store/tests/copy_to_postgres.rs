//! `Store::copy_into_postgres` : une base SQLite remplie, copiée dans un schéma PostgreSQL neuf.
//! Ne tourne que si `NEO_TEST_POSTGRES_URL` désigne un serveur.

use neo_store::{MessageOrder, NewKanbanTask, NewMessage, NewSession, Role, Store};

fn url() -> Option<String> {
    std::env::var("NEO_TEST_POSTGRES_URL").ok()
}

#[tokio::test]
async fn a_sqlite_store_is_copied_whole_and_identifiers_continue() {
    let Some(url) = url() else { return };
    let dir = tempfile::tempdir().unwrap();
    let src = Store::open_sqlite(&dir.path().join("neo.db")).unwrap();
    let mut ids = Vec::new();
    for i in 0..3 {
        let s = src
            .create_session(NewSession {
                model: "m".into(),
                system_prompt: "sys".into(),
                tools_json: "[]".into(),
                mcp_tools_json: "[]".into(),
                cwd: None,
            })
            .await
            .unwrap();
        for j in 0..250 {
            src.append_message(
                &s.id,
                NewMessage {
                    role: Role::User,
                    content: format!("s{i} m{j} l'apostrophe \\ et l'accent é"),
                    tool_calls_json: None,
                    tool_call_id: None,
                    interrupted: false,
                    display_kind: None,
                },
            )
            .await
            .unwrap();
        }
        ids.push(s.id);
    }
    let t = src
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: "copier".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let schema = format!("copy_{}", std::process::id());
    let dst = Store::open_postgres_in(&url, Some(&schema)).unwrap();
    let report = src.copy_into_postgres(&dst).await.unwrap();
    let rows = |t: &str| report.tables.iter().find(|(n, _)| n == t).map(|(_, r)| *r);
    assert_eq!(rows("sessions"), Some(3));
    assert_eq!(rows("messages"), Some(750));

    let n = dst
        .query_i64_for_tests("SELECT count(*) FROM messages", &[])
        .unwrap();
    assert_eq!(n, 750);
    let page = dst
        .messages_page(&ids[1], 10, 0, MessageOrder::Oldest)
        .await
        .unwrap();
    assert_eq!(page.total, 250);
    assert_eq!(page.rows[7].content, "s1 m7 l'apostrophe \\ et l'accent é");
    assert_eq!(dst.kanban_get_task(&t.id).await.unwrap().title, "copier");

    // Les séquences repartent après les identifiants copiés.
    let before = dst
        .query_i64_for_tests("SELECT max(id) FROM messages", &[])
        .unwrap();
    dst.append_message(
        &ids[0],
        NewMessage {
            role: Role::Assistant,
            content: "après".into(),
            tool_calls_json: None,
            tool_call_id: None,
            interrupted: false,
            display_kind: None,
        },
    )
    .await
    .unwrap();
    let after = dst
        .query_i64_for_tests("SELECT max(id) FROM messages", &[])
        .unwrap();
    assert!(after > before);

    // Une destination non vide est refusée.
    assert!(src.copy_into_postgres(&dst).await.is_err());
    dst.exec_for_tests(&format!("DROP SCHEMA {schema} CASCADE"), &[])
        .unwrap();
}
