//! RPC `share.list` and `share.set`: which agent may use which folder of the person's share folder.
//!
//! The server holds no right on the person's files. It asks `neo-share`, a service running under the person's
//! own account (`tools.share_socket`), which only acts inside that folder. Administrators only (`roles`).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use neo_store::profile::DEFAULT_PROFILE;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use super::{params_object, Ctx, RpcError, SessionLayer};

/// Name of the root agents reach the share folder by (`@share/…`), and where their daemons see it.
pub const SHARE_ROOT: &str = "share";
pub const SHARE_PATH: &str = "/srv/neo-share";
const MAX_REPLY_BYTES: u64 = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(120);
const SHARE_FAILED: i64 = 5001;

fn failed(message: impl Into<String>) -> RpcError {
    RpcError::new(SHARE_FAILED, message.into())
}

async fn ask(socket: &Path, request: Value) -> Result<Value, RpcError> {
    let exchange = async {
        let mut sock = UnixStream::connect(socket).await?;
        sock.write_all(format!("{request}\n").as_bytes()).await?;
        let mut line = String::new();
        BufReader::new(sock.take(MAX_REPLY_BYTES))
            .read_line(&mut line)
            .await?;
        std::io::Result::Ok(line)
    };
    let line = tokio::time::timeout(TIMEOUT, exchange)
        .await
        .map_err(|_| failed("the share service did not answer in time"))?
        .map_err(|e| failed(format!("cannot reach the share service: {}", e.kind())))?;
    serde_json::from_str(&line).map_err(|_| failed("the share service answered nothing readable"))
}

/// What the client is given: the agents by their identifier (`neo` is stored as `default`).
fn shown(reply: &Value) -> Result<Value, RpcError> {
    if reply["ok"] != true {
        return Err(failed(reply["error"].as_str().unwrap_or("refused")));
    }
    let folders: Vec<Value> = reply["folders"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| {
            let agents: serde_json::Map<String, Value> = f["agents"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(a, x)| {
                    let id = if a == "neo" { DEFAULT_PROFILE } else { a };
                    (id.to_owned(), x.clone())
                })
                .collect();
            json!({"name": f["name"], "agents": agents})
        })
        .collect();
    Ok(json!({"enabled": true, "path": reply["path"], "folders": folders}))
}

pub(super) async fn list(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    _params: Value,
) -> Result<Value, RpcError> {
    let Some(socket) = &layer.root_config.tools.share_socket else {
        return Ok(json!({"enabled": false, "folders": []}));
    };
    shown(&ask(socket, json!({"op": "list"})).await?)
}

pub(super) async fn set(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let field = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or_default();
    let (folder, agent, access) = (field("folder"), field("agent"), field("access"));
    let Some(socket) = &layer.root_config.tools.share_socket else {
        return Err(failed("no share folder is set up on this server"));
    };
    if !layer.profiles.exists(agent) {
        return Err(failed("unknown agent"));
    }
    // A new agent has no Linux account before its first tool call: made now, rights need it.
    if access != "none" {
        if let Some(tools) = &layer.tools {
            tools
                .ensure_daemon(agent)
                .await
                .map_err(|e| failed(e.to_string()))?;
        }
    }
    let request = json!({"op": "set", "folder": folder, "agent": agent, "access": access});
    shown(&ask(socket, request).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_root_agent_keeps_its_identifier() {
        let reply = json!({"ok": true, "path": "/home/a/neo-share",
            "folders": [{"name": "site", "agents": {"neo": "rw", "coder": "ro"}}]});
        let v = shown(&reply).unwrap();
        assert_eq!(
            v["folders"][0]["agents"],
            json!({"default": "rw", "coder": "ro"})
        );
        assert!(shown(&json!({"ok": false, "error": "no"})).is_err());
    }
}
