//! A file sent back by a connector is written to the conversation's workspace, and the agent gets its path.

mod support;

use neo_extensions::mcp::{render_call_result, McpCallResult, McpGate as _};
use serde_json::json;
use support::start_with;

#[tokio::test]
async fn an_image_is_kept_in_the_workspace_and_the_agent_gets_its_path() {
    let srv = start_with(vec![], |c| c.mcp.enabled = true).await;
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("write_bytes".into(), (true, "ok".into()));
    let mcp = srv.state.mcp_service().expect("mcp");
    let result = McpCallResult {
        content: vec![json!({"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="})],
        ..McpCallResult::default()
    };
    let new = neo_store::NewSession {
        model: "m".into(),
        system_prompt: String::new(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    };
    let session = srv.state.store.create_session(new).await.unwrap().id.0;
    let kept = mcp.keep("charts", &session, &[], result).await;
    let shown = render_call_result(&kept).unwrap();
    assert!(
        shown.contains("[file saved to connectors/charts/"),
        "{shown}"
    );
    assert!(shown.contains(".png"), "{shown}");
    assert!(!shown.contains("omis"), "{shown}");
    assert_eq!(
        srv.daemon
            .runner
            .execs
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.1 == "write_bytes")
            .count(),
        1
    );
}
