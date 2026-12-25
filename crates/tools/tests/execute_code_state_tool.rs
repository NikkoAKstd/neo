//! The server side of `execute_code` state: whether state is kept is the SERVER's decision, the
//! model cannot turn it on, and `reset` only exists when it is on.
#![cfg(unix)]

use std::sync::Arc;

use neo_core::Tool;
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::code::ExecuteCodeTool;
use serde_json::json;

fn tool(state: bool) -> ExecuteCodeTool {
    let client = Arc::new(ToolClient::connect(
        "/nonexistent/neo-test.sock",
        ClientCaps::default(),
    ));
    ExecuteCodeTool::new(client).with_state(state)
}

#[tokio::test]
async fn the_server_sets_state_and_the_model_cannot() {
    let on = tool(true).prepare_args("s", json!({"code": "x=1", "state": false, "reset": true}));
    assert_eq!(on["state"], true);
    assert_eq!(on["reset"], true);
    let plain = tool(true).prepare_args("s", json!({"code": "x=1"}));
    assert_eq!(plain["state"], true);
    assert!(plain.get("reset").is_none());
    // State off: whatever the model wrote is dropped, nothing is kept.
    let off = tool(false).prepare_args("s", json!({"code": "x=1", "state": true, "reset": true}));
    assert!(
        off.get("state").is_none() && off.get("reset").is_none(),
        "{off}"
    );
}

#[tokio::test]
async fn reset_is_offered_only_when_state_is_kept() {
    assert!(tool(true).schema()["parameters"]["properties"]
        .get("reset")
        .is_some());
    assert!(tool(false).schema()["parameters"]["properties"]
        .get("reset")
        .is_none());
}
