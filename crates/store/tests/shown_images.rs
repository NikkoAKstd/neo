//! An image a kept conversation or task names is one that is shown: nothing else decides what may be removed.

use neo_store::{NewMessage, NewSession, Role, Store};

#[tokio::test]
async fn what_a_conversation_or_a_job_names_is_shown() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(&dir.path().join("neo.db")).unwrap();
    let session = s
        .create_session(NewSession {
            model: "m".into(),
            system_prompt: String::new(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap();
    let kept = "dashboard_1_abababababababababababababababab_photo.png";
    let message = NewMessage {
        role: Role::User,
        content: format!("Examine it with vision_analyze using image_url: /uploads/{kept}."),
        tool_calls_json: None,
        tool_call_id: None,
        interrupted: false,
        display_kind: None,
    };
    s.append_message(&session.id, message).await.unwrap();
    let shown = s.shown_images().await.unwrap();
    assert_eq!(shown.into_iter().collect::<Vec<_>>(), [kept]);
    // The conversation gone, nothing shows the image any more.
    s.delete_session(&session.id).await.unwrap();
    assert!(s.shown_images().await.unwrap().is_empty());
}
