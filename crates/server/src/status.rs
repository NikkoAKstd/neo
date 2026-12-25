//! Public discovery endpoints: `/api/auth/providers` and `/api/status`.
//! Shapes follow `tests/contract/recorded/auth_native.jsonl` lines 1-2.

use axum::extract::State;
use axum::Json;

use crate::AppState;
use serde_json::{json, Value};

/// Name of the single login provider (the Tailscale identity).
pub const PROVIDER: &str = "tailscale";

pub async fn providers() -> Json<Value> {
    Json(json!({
        "providers": [{
            "name": PROVIDER,
            "display_name": "Tailscale",
            "supports_password": false
        }]
    }))
}

/// State of the tools for `/api/status`: `disabled` (`tools.enabled` false),
/// `unavailable` (enabled, daemon unreachable now) or `available`. Sessions
/// created while it is not `available` have no tools. The socket path and
/// anything else about the daemon stay out of it.
fn tools_state(app: &AppState) -> Value {
    let enabled = app.config.tools.enabled && app.sessions.tools.is_some();
    let available = enabled
        && app
            .sessions
            .tools
            .as_ref()
            .is_some_and(|c| c.is_available());
    let state = match (enabled, available) {
        (false, _) => "disabled",
        (true, false) => "unavailable",
        (true, true) => "available",
    };
    json!({ "enabled": enabled, "available": available, "state": state })
}

/// `GET /api/health`: public liveness probe, shaped like upstream's (`ok`, `version`,
/// `displayVersion`, `commit`, `auth_required`). Hermex reads `version`; `commit` is the commit this
/// binary was built from (`+dirty` when tracked files were modified), to tell what runs on a host.
pub async fn health() -> Json<Value> {
    let version = env!("CARGO_PKG_VERSION");
    Json(json!({
        "ok": true,
        "version": version,
        "displayVersion": version,
        "commit": env!("NEO_GIT_COMMIT"),
        "auth_required": true,
    }))
}

pub async fn status(State(app): State<AppState>) -> Json<Value> {
    Json(json!({
        "tools": tools_state(&app),
        "version": env!("CARGO_PKG_VERSION"),
        "release_date": "unknown",
        "config_version": 0,
        "latest_config_version": 0,
        "can_update_neo": false,
        "gateway_running": false,
        "gateway_state": null,
        "gateway_platforms": {},
        "gateway_exit_reason": null,
        "gateway_updated_at": null,
        "gateway_heartbeat_stale_s": null,
        "gateway_shared_with": null,
        "active_agents": 0,
        "gateway_busy": false,
        "gateway_drainable": false,
        "restart_drain_timeout": 0.0,
        "active_sessions": 0,
        "auth_required": true,
        "auth_providers": [PROVIDER],
        "auth_flows": ["native_pkce"],
        "nous_session_valid": "unknown",
        "install_id": "neo",
        "shared_profile_warning": false,
        "components": {
            "gateway": {"status": "degraded", "state": "stopped"},
            "dashboard": {"status": "ok", "recent_unhandled_errors": 0, "last_error_at": null, "selftest": "unknown"},
            "storage": {"status": "ok"},
            "platforms": {"status": "ok", "configured": 0, "connected": 0}
        },
        "overall": "degraded",
        "memory": {
            "pressure": "unknown", "gateway_rss_mb": null, "system_total_mb": null,
            "system_available_mb": null, "swap_used_mb": null, "sampled_at": null,
            "last_boot_unclean": false, "last_boot_suspected_oom": false, "boot_id": null
        },
        "disk": {"pressure": "ok", "total_mb": 0, "free_mb": 0, "used_percent": 0.0},
        "profiles": ["default"],
        "parked_profiles": [],
        "gateway_mode": "none",
        "multiplex_standalone_reason": null
    }))
}
