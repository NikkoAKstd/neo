//! neo-server: HTTP/WebSocket front end (library part, used by the binary
//! and by integration tests).

/// La version de ce binaire, à montrer et à comparer : `1.18.0`, ou `1.18.0-dev+4c56139` compilé hors
/// d'une release (`build.rs`). `CARGO_PKG_VERSION` est ancien sur les branches.
pub const VERSION: &str = env!("NEO_VERSION");

pub mod agent_tools;
pub mod app;
pub mod auth;
pub mod auto_router;
pub mod automations;
pub mod aux_model;
pub mod backup;
pub mod budget;
pub mod chat;
pub mod clock;
pub mod code;
pub mod computer;
pub mod config_tool;
pub mod context;
pub mod cron;
pub mod curator;
pub mod doctor;
pub mod drawio_mcp;
pub mod engines;
pub mod envs;
pub mod extensions;
pub mod fan_out;
pub mod fullbackup;
pub mod governance;
pub mod ha;
pub mod hook_auth;
pub mod hooks;
pub mod interview;
pub mod kanban;
pub mod limits;
pub mod live;
pub mod live_check;
pub mod local_api;
pub mod log;
pub mod maintenance;
pub mod memory_curator;
pub mod memory_http;
pub mod methods;
pub mod model_check;
pub mod model_keys;
pub mod model_ranking;
pub mod month_report;
pub mod netcheck;
pub mod openai_api;
pub mod oracle;
pub mod plugins;
pub mod policy;
pub mod profile_tool;
pub mod project_tool;
pub mod push;
pub mod rest;
pub mod role_gate;
pub mod roles;
pub mod room_triggers;
pub mod roots;
pub mod routes_auth;
pub mod runs;
pub mod runtime;
pub mod secrets;
pub mod semantic;
pub mod skill_lifecycle;
pub mod skill_review;
pub mod skills_hub;
pub mod stats;
pub mod status;
pub mod studio;
pub mod subagents;
pub mod system_prompt;
pub mod task_owner;
pub mod telemetry;
pub mod trace_timeline;
pub mod tracing;
pub mod updater;
pub mod uploads;
pub mod voices;
pub mod web;
pub mod webhooks;
pub mod workflow;
pub mod ws;

pub use app::{
    bind_listener, connect_mcp, connect_tools, router, run_token_purge, serve, serve_until,
    AppState, AuthState, DB_FILE,
};
