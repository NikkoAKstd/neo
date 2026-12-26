//! `/api/tools/toolsets*`: the tools tab of the app, read only.
//!
//! `GET` lists eight static groups in the recorded shape (`toolsets.jsonl`: `name`, `label`,
//! `description`, `platform`, `platform_label`, `enabled`, `available`, `configured`, `tools`;
//! labels, order and platform fields as recorded) with the names of the Rust tools. `enabled`
//! is what the configuration offers to NEW sessions. Any write answers 403: the toolsets are
//! configured on the host (`config.yaml`), no route here writes configuration.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::{check_profile, Params, RestError};
use crate::app::AppState;
use crate::routes_auth::authenticate;

/// Recorded order, label and description (names of the Rust tools).
struct Group {
    name: &'static str,
    label: &'static str,
    description: &'static str,
    tools: &'static [&'static str],
}

const GROUPS: [Group; 8] = [
    Group {
        name: "web",
        label: "Web Search & Scraping",
        description: "web_search, web_fetch",
        tools: &["web_fetch", "web_search"],
    },
    Group {
        name: "terminal",
        label: "Terminal & Processes",
        description: "shell_exec",
        tools: &["shell_exec"],
    },
    Group {
        name: "file",
        label: "File Operations",
        description: "read_file, write_file, patch_file, search_files, list_dir",
        tools: &[
            "code_intel",
            "list_dir",
            "patch_file",
            "read_file",
            "search_files",
            "write_file",
        ],
    },
    Group {
        name: "code_execution",
        label: "Code Execution",
        description: "execute_code",
        tools: &["execute_code"],
    },
    Group {
        name: "skills",
        label: "Skills",
        description: "skills_list, skill_view",
        tools: &["skill_view", "skills_list"],
    },
    Group {
        name: "memory",
        label: "Memory",
        description: "memory",
        tools: &["memory"],
    },
    Group {
        name: "clarify",
        label: "Clarifying Questions",
        description: "clarify",
        tools: &["clarify"],
    },
    Group {
        name: "delegation",
        label: "Task Delegation",
        description: "delegate_task, explore, fan_out, workflow",
        tools: &["delegate_task", "explore", "fan_out", "workflow"],
    },
];

/// The groups, in the recorded order: `(name, label, tools)`.
pub(crate) fn groups() -> Vec<(&'static str, &'static str, &'static [&'static str])> {
    GROUPS.iter().map(|g| (g.name, g.label, g.tools)).collect()
}

/// The groups of `names` that a restriction to `allowed` takes away: the tools to remove.
pub(crate) fn tools_outside(allowed: &[String]) -> Vec<&'static str> {
    GROUPS
        .iter()
        .filter(|g| !allowed.iter().any(|a| a == g.name))
        .flat_map(|g| g.tools.iter().copied())
        .collect()
}

const FORBIDDEN: &str = "toolsets are configured on the host (config.yaml)";

async fn authed(app: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    authenticate(app, headers)
        .await
        .map(|_| ())
        .map_err(IntoResponse::into_response)
}

/// `GET /api/tools/toolsets`
pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let params = match Params::parse(uri.query()) {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    if let Err(e) = check_profile(&params) {
        return e.into_response();
    }
    let tools_on = app.config.tools.enabled;
    let ext = app.sessions.extensions.as_ref();
    let skills_on = ext.is_some_and(|e| e.skills_enabled());
    let memory_on = ext.is_some_and(|e| e.memory_enabled());
    let search_key = ext.is_some_and(|e| e.web_search_configured());
    let rows: Vec<Value> = GROUPS
        .iter()
        .map(|g| {
            let enabled = match g.name {
                "skills" => skills_on,
                "memory" => memory_on,
                _ => tools_on,
            };
            // `web` works with the Tavily key or through `web_fetch` (offered with the tools).
            let configured = g.name != "web" || search_key || tools_on;
            // `code_intel` is only offered when its setting is on: not listed otherwise.
            let intel = app.config.tools.code_intel.enabled;
            let tools: Vec<&str> = g
                .tools
                .iter()
                .copied()
                .filter(|t| intel || *t != "code_intel")
                .collect();
            let mut description = g.description.to_owned();
            if intel && g.tools.contains(&"code_intel") {
                description.push_str(", code_intel");
            }
            json!({
                "name": g.name,
                "label": g.label,
                "description": description,
                "platform": "cli",
                "platform_label": "CLI",
                "enabled": enabled,
                "available": enabled,
                "configured": configured,
                "tools": tools,
            })
        })
        .collect();
    Json(rows).into_response()
}

/// Any write on a toolset: refused.
pub(super) async fn forbidden(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    RestError::Detail(StatusCode::FORBIDDEN, FORBIDDEN.into()).into_response()
}

/// Reads below a toolset (`…/{name}`, `…/{name}/config`): no such route, empty 404.
pub(super) async fn absent(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    StatusCode::NOT_FOUND.into_response()
}
