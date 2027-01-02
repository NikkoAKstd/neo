//! REST read routes of the app's first screen and transcript, shaped after
//! the recordings of the Python server (`tests/contract/recorded/rest_*.jsonl`).
//!
//! Errors are `{"detail": …}` with fixed messages, in the two recorded forms:
//! a string (400/404) and FastAPI's list of `{type, loc, msg, input, ctx?}`
//! (422). Hostile input never reaches SQL as anything but a bound value and is
//! never echoed back (see [`echo`]).

pub mod access_log;
mod agent_export;
pub use agent_export::export_here as export_agent;
pub use agent_preview::check_folder as check_agent_folder;
pub use agent_preview::examine_here as examine_agent_file;
pub use agent_preview::import_here as import_agent_file;
mod agent_import;
mod agent_preview;
mod ai_edit;
mod analytics;
mod api_keys;
mod approval_rules;
mod artifact_live;
mod artifacts;
pub(crate) mod audio;
mod automations;
mod backup;
mod chat;
mod chat_setup;
mod commands;
mod cron;
mod doctor;
mod engine_auth;
mod feed;
pub(crate) mod fs;
pub(crate) mod git;
pub(crate) mod governance;
pub(crate) mod hooks;
mod kanban;
mod mcp;
mod mcp_catalog;
mod mcp_registry;
mod memory;
mod model_catalog;
mod model_keys;
mod office;
pub(crate) use model_catalog::{fetch_models_doc, normalize_catalog};
mod oracle;
mod provider_balance;
mod providers;
mod push;
mod ratings;
pub(crate) mod scim;
mod semantic;
mod server_config;
mod session_import;
mod studio;
mod update;
mod voices;
/// Row shape shared with the `mcp.servers.list` method.
/// Le catalogue intégré, pour la méthode `mcp.catalog`.
pub(crate) fn mcp_catalog_entries() -> &'static [mcp_catalog::Entry] {
    mcp_catalog::ENTRIES
}

pub(crate) mod mcp_shape {
    pub(crate) use super::mcp::{rest_row, shown};
}
mod agent_builder;
mod interface;
pub(crate) use interface::current as interface_now;
mod marketplaces;
mod mods;
mod mutations;
mod offline;
mod plugins;
mod profiles;
mod projects;
mod search;
mod sessions;
mod settings;
pub mod shares;
mod skill_lifecycle;
mod skills;
mod skills_hub;
pub(crate) mod toolsets;
mod uploads;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use percent_encoding::percent_decode_str;
use serde_json::{json, Value};

use crate::app::AppState;

/// Longest raw query string accepted (the app's own is ~150 bytes).
const MAX_QUERY: usize = 4096;
/// Longest `input` value echoed in a 422 body.
const MAX_ECHO: usize = 16;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/profiles", get(profiles::list).post(profiles::create))
        .route(
            "/api/profiles/{name}",
            axum::routing::delete(profiles::delete),
        )
        .route(
            "/api/profiles/{name}/avatar",
            axum::routing::put(profiles::put_avatar),
        )
        .route("/api/profiles/active", get(profiles::active))
        .route("/api/profiles/{name}/export", get(agent_export::get))
        .route(
            "/api/agent-import",
            post(agent_preview::create).layer(axum::extract::DefaultBodyLimit::max(
                agent_preview::MAX_BODY,
            )),
        )
        .route(
            "/api/agent-import/preview",
            post(agent_preview::preview).layer(axum::extract::DefaultBodyLimit::max(
                agent_preview::MAX_BODY,
            )),
        )
        .route(
            "/api/profiles/{name}/builder",
            get(agent_builder::get).put(agent_builder::put_meta),
        )
        .route(
            "/api/profiles/{name}/builder/validate",
            axum::routing::post(agent_builder::validate),
        )
        .route(
            "/api/profiles/{name}/skills",
            axum::routing::put(agent_builder::put_skills),
        )
        .route(
            "/api/profiles/{name}/http-tools",
            axum::routing::put(agent_builder::put_http_tools),
        )
        .route(
            "/api/profiles/{name}/mcp",
            axum::routing::put(agent_builder::put_mcp),
        )
        .route(
            "/api/profiles/{name}/policy",
            axum::routing::put(agent_builder::put_policy),
        )
        .route(
            "/api/profiles/{name}/tests",
            axum::routing::put(agent_builder::put_tests),
        )
        .route(
            "/api/profiles/{name}/subagents/{agent}",
            axum::routing::put(agent_builder::put_subagent).delete(agent_builder::delete_subagent),
        )
        .route("/api/oracle", get(oracle::status))
        .route("/api/oracle/settings", put(oracle::settings))
        .route("/api/oracle/settings/calendars", post(oracle::add_calendar))
        .route(
            "/api/oracle/settings/calendars/{id}",
            axum::routing::delete(oracle::remove_calendar),
        )
        .route(
            "/api/oracle/settings/mail",
            put(oracle::set_mail).delete(oracle::remove_mail),
        )
        .route("/api/oracle/conversation", post(oracle::new_conversation))
        .route("/api/oracle/brief", post(oracle::brief))
        .route("/api/oracle/night", post(oracle::night))
        .route("/api/oracle/notes", put(oracle::notes))
        .route("/api/oracle/work/{id}/close", post(oracle::close))
        .route("/api/deployment", get(governance::deployment))
        .route("/api/welcome", post(governance::welcomed))
        .route("/api/audit", get(governance::audit))
        .route("/api/audit/verify", get(governance::audit_verify))
        .route("/api/audit/export", get(governance::audit_export))
        .route("/api/users", get(governance::users))
        .route(
            "/api/users/{login}",
            axum::routing::delete(governance::purge_user),
        )
        .route("/api/users/{login}/export", get(governance::export_user))
        .route("/api/users/{login}/access", get(governance::access))
        .route("/api/users/{login}/departure", get(governance::departure))
        .route("/api/users/{login}/transfer", post(governance::transfer))
        .route(
            "/api/users/{login}/{action}",
            post(governance::set_disabled),
        )
        .route(
            "/api/db-backup",
            get(governance::db_backups).post(governance::db_backup_now),
        )
        .route("/api/profiles/sessions", get(sessions::list))
        .route("/api/sessions/search", get(sessions::search))
        .route("/api/search", get(search::everything))
        .route("/api/search/documents", get(search::documents))
        .route("/api/offline", get(offline::recent))
        .route("/api/plugins/kanban/config", get(kanban::config))
        .route(
            "/api/plugins/kanban/boards",
            get(kanban::boards).post(kanban::create_board),
        )
        .route(
            "/api/plugins/kanban/boards/{slug}",
            patch(kanban::update_board).delete(kanban::archive_board),
        )
        .route(
            "/api/plugins/kanban/boards/{slug}/switch",
            post(kanban::switch_board),
        )
        .route("/api/plugins/kanban/board", get(kanban::board))
        .route("/api/plugins/kanban/tasks", post(kanban::create_task))
        .route("/api/plugins/kanban/tasks/bulk", post(kanban::bulk))
        .route(
            "/api/plugins/kanban/tasks/{id}",
            get(kanban::task)
                .patch(kanban::update_task)
                .delete(kanban::delete_task),
        )
        .route("/api/plugins/kanban/tasks/{id}/log", get(kanban::task_log))
        .route(
            "/api/plugins/kanban/tasks/{id}/comments",
            post(kanban::comment),
        )
        .route(
            "/api/plugins/kanban/tasks/{id}/reclaim",
            post(kanban::reclaim),
        )
        .route(
            "/api/plugins/kanban/tasks/{id}/reassign",
            post(kanban::reassign),
        )
        .route(
            "/api/plugins/kanban/tasks/{id}/specify",
            post(kanban::specify),
        )
        .route(
            "/api/plugins/kanban/tasks/{id}/decompose",
            post(kanban::decompose),
        )
        .route(
            "/api/plugins/kanban/tasks/{id}/owner",
            post(kanban::set_owner),
        )
        .route(
            "/api/plugins/kanban/tasks/{id}/owner/accept",
            post(kanban::accept_owner),
        )
        .route("/api/plugins/kanban/estimate", post(kanban::estimate_text))
        .route(
            "/api/plugins/kanban/tasks/{id}/estimate",
            post(kanban::estimate_task),
        )
        .route("/api/plugins/kanban/dispatch", post(kanban::dispatch))
        .route(
            "/api/plugins/kanban/links",
            post(kanban::add_link).delete(kanban::delete_link),
        )
        .route(
            "/api/plugins/kanban/tasks/{id}/attachments",
            get(kanban::list_attachments).post(kanban::upload_attachment),
        )
        .route(
            "/api/plugins/kanban/attachments/{id}",
            get(kanban::download_attachment).delete(kanban::remove_attachment),
        )
        .route("/api/plugins/kanban/diagnostics", get(kanban::diagnostics))
        .route("/api/plugins/kanban/stats", get(kanban::stats))
        .route("/api/plugins/kanban/assignees", get(kanban::assignees))
        .route("/api/plugins/kanban/workflow", get(kanban::workflow))
        .route(
            "/api/plugins/kanban/workers/active",
            get(kanban::active_workers),
        )
        .route("/api/plugins/kanban/runs/{id}", get(kanban::get_run))
        .route(
            "/api/plugins/kanban/runs/{id}/inspect",
            get(kanban::inspect_run),
        )
        .route(
            "/api/plugins/kanban/runs/{id}/terminate",
            post(kanban::terminate_run),
        )
        .route(
            "/api/plugins/kanban/boards/import",
            post(kanban::import_board),
        )
        .route(
            "/api/plugins/kanban/boards/{slug}/export",
            post(kanban::export_board),
        )
        .route("/api/plugins/kanban/profiles", get(kanban::profiles))
        .route(
            "/api/plugins/kanban/profiles/{name}",
            patch(kanban::set_profile_description),
        )
        .route(
            "/api/plugins/kanban/profiles/{id}/describe-auto",
            post(kanban::describe_auto),
        )
        .route("/api/plugins/kanban/projects", get(kanban::projects))
        .route(
            "/api/plugins/kanban/orchestration",
            get(kanban::orchestration).put(kanban::update_orchestration),
        )
        .route(
            "/api/plugins/kanban/model-options",
            get(kanban::model_options),
        )
        .route("/api/plugins/kanban/events", get(kanban::events))
        .route("/api/fs/roots", get(fs::roots))
        .route("/api/projects", get(projects::list))
        .route("/api/projects/{id}/documents", get(projects::documents))
        .route("/api/projects/{id}/semantic", get(projects::semantic))
        .route(
            "/api/projects/starters",
            get(projects::starters).post(projects::create_starters),
        )
        .route(
            "/api/projects/{id}/shares",
            get(projects::get_shares).put(projects::put_shares),
        )
        .route("/api/fs/git-root", get(git::root))
        .route("/api/git/status", get(git::status))
        .route("/api/git/gh-auth", get(git::gh_auth))
        .route("/api/git/worktrees", get(git::worktrees))
        .route("/api/git/branches", get(git::branches))
        .route("/api/git/base-branches", get(git::base_branches))
        .route("/api/git/review/list", get(git::review_list))
        .route("/api/git/review/diff", get(git::review_diff))
        .route("/api/git/file-diff", get(git::file_diff))
        .route("/api/git/review/commit-context", get(git::commit_context))
        .route("/api/git/review/rev-parse", get(git::rev_parse))
        .route("/api/git/review/ship-info", get(git::ship_info))
        .route("/api/git/review/pr-list", post(git::pr_list))
        .route("/api/git/review/stage", post(git::stage))
        .route("/api/git/review/unstage", post(git::unstage))
        .route("/api/git/review/revert", post(git::revert))
        .route("/api/git/review/commit", post(git::commit))
        .route("/api/git/review/push", post(git::push))
        .route("/api/git/review/create-pr", post(git::push))
        .route("/api/git/branch/switch", post(git::switch_branch))
        .route("/api/chat/image-upload", post(uploads::image))
        .route("/api/commands", get(commands::list))
        .route(
            "/api/commands/{name}",
            put(commands::save).delete(commands::remove),
        )
        .route(
            "/api/voices",
            get(voices::list)
                .post(voices::add)
                .layer(axum::extract::DefaultBodyLimit::max(voices::MAX_BODY)),
        )
        .route("/api/voices/{id}", axum::routing::delete(voices::remove))
        .route("/api/voices/{id}/test", post(voices::test))
        .route("/api/audio/transcribe", post(audio::transcribe_audio))
        .route("/api/audio/speak", post(audio::speak))
        .route("/api/audio/voice-config", get(audio::voice_config))
        .route("/api/files/read", get(memory::read))
        .route("/api/files/upload", post(memory::upload))
        .route("/api/memory", get(memory::status))
        .route("/api/memory/entries", post(memory::add_entry))
        .route("/api/memory/consolidation", get(memory::consolidation))
        .route(
            "/api/memory/consolidation/run",
            post(memory::consolidation_run),
        )
        .route(
            "/api/memory/consolidation/{profile}/{target}/approve",
            post(memory::consolidation_approve),
        )
        .route(
            "/api/memory/consolidation/{profile}/{target}/reject",
            post(memory::consolidation_reject),
        )
        .route("/api/sessions/{id}/approval", post(push::answer_approval))
        .route("/api/approvals/rules", get(approval_rules::list))
        .route("/api/chat/accounts", get(chat::list).post(chat::code))
        .route(
            "/api/chat/accounts/{id}",
            axum::routing::post(chat::confirm).delete(chat::remove),
        )
        .route("/api/chat/setup", get(chat_setup::get))
        .route(
            "/api/chat/setup/{platform}",
            put(chat_setup::put).delete(chat_setup::close),
        )
        .route("/api/chat/setup/teams/package", get(chat_setup::package))
        .route(
            "/api/semantic",
            get(semantic::status)
                .post(semantic::pause)
                .delete(semantic::erase),
        )
        .route("/api/api-keys", get(api_keys::list).post(api_keys::create))
        .route(
            "/api/api-keys/{id}",
            axum::routing::delete(api_keys::remove),
        )
        .route(
            "/api/approvals/rules/{id}",
            axum::routing::delete(approval_rules::remove),
        )
        .route("/api/push/web", get(push::web_key))
        .route("/api/push/web/subscribe", post(push::web_subscribe))
        .route("/api/push/web/unsubscribe", post(push::web_unsubscribe))
        .route("/api/push/web/test", post(push::web_test))
        .route("/api/plugins/hermex-push/pairing", get(push::pairing))
        .route(
            "/api/plugins/hermex-push/capabilities",
            get(push::capabilities),
        )
        .route(
            "/api/profiles/{name}/soul",
            get(memory::soul).put(memory::set_soul),
        )
        .route("/api/analytics/usage", get(analytics::usage))
        .route("/api/analytics/models", get(analytics::models))
        .route("/api/analytics/cost", get(analytics::cost))
        .route("/api/analytics/month", get(analytics::month))
        .route("/api/fs/list", get(fs::list))
        .route("/api/fs/read-text", get(fs::read_text))
        .route("/api/fs/write-text", post(fs::write_text))
        .route("/api/fs/delete", post(fs::delete_path))
        .route("/api/fs/mkdir", post(fs::mkdir))
        .route("/api/fs/rename", post(fs::rename))
        .route("/api/fs/upload", post(fs::upload))
        .route("/api/fs/upload-media", post(fs::upload_media))
        .route("/api/fs/read-data-url", get(fs::read_data_url))
        .route("/api/fs/download", get(fs::download))
        .route(
            "/api/config",
            get(settings::get_config).put(settings::put_config),
        )
        .route("/api/config/schema", get(settings::config_schema))
        .route(
            "/api/env",
            get(settings::get_env)
                .put(settings::put_env)
                .delete(settings::delete_env),
        )
        .route("/api/model/info", get(settings::model_info))
        .route("/api/model/options", get(settings::model_options))
        .route("/api/model/auxiliary", get(settings::model_auxiliary))
        .route(
            "/api/model/ranking/refresh",
            post(settings::model_ranking_refresh),
        )
        .route(
            "/api/model/data/refresh",
            post(settings::model_data_refresh),
        )
        .route("/api/model/set", post(settings::model_set))
        .route("/api/model/catalog", get(model_catalog::catalog))
        .route("/api/model/declare", post(model_catalog::declare))
        .route("/api/model/delete", post(model_catalog::delete))
        .route("/api/model/update", post(model_catalog::update))
        .route(
            "/api/server-config",
            get(server_config::get).put(server_config::put),
        )
        .route("/api/server/reload-models", post(providers::reload))
        .route("/api/import/preview", post(agent_import::preview))
        .route("/api/import/apply", post(agent_import::apply))
        .route("/api/automations", get(automations::get))
        .route("/api/engine/auth", get(engine_auth::list))
        .route("/api/engine/login", post(engine_auth::login))
        .route("/api/engine/login/code", post(engine_auth::login_code))
        .route("/api/engine/login/cancel", post(engine_auth::login_cancel))
        .route("/api/engine/logout", post(engine_auth::logout))
        .route("/api/engine/install", post(engine_auth::install_cli))
        .route(
            "/api/engine/limits",
            axum::routing::put(engine_auth::put_limits),
        )
        .route(
            "/api/engine/token",
            axum::routing::put(engine_auth::put_token).delete(engine_auth::delete_token),
        )
        .route("/api/role", get(automations::role))
        .route("/api/studio", get(studio::status))
        .route("/api/studio/{editor}/install", post(studio::install_editor))
        .route("/api/update", get(update::status))
        .route("/api/update/check", post(update::check))
        .route("/api/update/install", post(update::install))
        .route("/api/doctor", get(doctor::list))
        .route("/api/maintenance", get(settings::maintenance))
        .route("/api/server/message", put(settings::put_message))
        .route("/api/doctor/fix", post(doctor::fix))
        .route(
            "/api/doctor/live",
            get(doctor::live_plan).post(doctor::live_run),
        )
        .route("/api/backup", get(backup::status))
        .route("/api/backup/run", post(backup::run))
        .route("/api/backup/full/run", post(backup::run_full))
        .route("/api/backup/restore", post(backup::restore))
        .route("/api/artifacts", get(artifacts::list))
        .route(
            "/api/artifacts/{id}",
            get(artifacts::one)
                .patch(artifacts::patch)
                .delete(artifacts::delete),
        )
        .route("/api/artifacts/bulk", post(artifacts::bulk))
        .route(
            "/api/artifact-folders",
            get(artifacts::folders).post(artifacts::folder_create),
        )
        .route(
            "/api/artifact-folders/{id}",
            axum::routing::patch(artifacts::folder_rename).delete(artifacts::folder_delete),
        )
        .route("/api/artifacts/{id}/versions", get(artifacts::versions))
        .route(
            "/api/artifacts/{id}/live",
            get(artifact_live::get).delete(artifact_live::delete),
        )
        .route(
            "/api/artifacts/{id}/image-service",
            post(ai_edit::image_service)
                .layer(axum::extract::DefaultBodyLimit::max(ai_edit::MAX_BODY)),
        )
        .route(
            "/api/artifacts/{id}/ai-edit",
            post(ai_edit::ai_edit).layer(axum::extract::DefaultBodyLimit::max(ai_edit::MAX_BODY)),
        )
        .route(
            "/api/artifacts/{id}/content",
            put(artifacts::put_content)
                .layer(axum::extract::DefaultBodyLimit::max(artifacts::MAX_BODY)),
        )
        .route(
            "/api/artifacts/{id}/preview",
            get(artifacts::get_preview)
                .put(artifacts::put_preview)
                .layer(axum::extract::DefaultBodyLimit::max(artifacts::MAX_BODY)),
        )
        .route("/api/feed", get(feed::list).post(feed::post))
        .route("/api/feed/seen", post(feed::seen))
        .route("/api/provider/list", get(providers::list))
        .route("/api/provider/balance", get(provider_balance::get))
        .route("/api/provider/save", post(providers::save))
        .route("/api/provider/delete", post(providers::delete))
        .route("/api/provider/test", post(providers::test))
        .route(
            "/api/server/restart",
            post(settings::restart).delete(settings::cancel_restart),
        )
        .route("/api/sessions", get(sessions::list))
        .route("/api/sessions/{id}/messages", get(sessions::messages))
        .route("/api/sessions/import", post(session_import::import))
        .route("/api/sessions/{id}/export", get(sessions::export))
        .route("/api/sessions/{id}/ratings", get(ratings::list))
        .route(
            "/api/sessions/{id}/ratings/{message}",
            put(ratings::set).delete(ratings::remove),
        )
        .route("/api/ratings", get(ratings::totals))
        .route("/api/ratings/export", get(ratings::export))
        .route("/api/sessions/{id}/interviews", get(crate::interview::list))
        .route(
            "/api/sessions/{id}/interviews/{interview}",
            axum::routing::delete(crate::interview::remove),
        )
        .route(
            "/api/sessions/{id}/shares",
            get(shares::list).post(shares::create),
        )
        .route(
            "/api/sessions/{id}/shares/{share}",
            axum::routing::delete(shares::remove),
        )
        .route(
            "/api/sessions/{id}/mutation-snapshot",
            get(sessions::mutation_snapshot),
        )
        .route(
            "/api/sessions/{id}",
            get(sessions::one)
                .patch(mutations::patch_session)
                .delete(mutations::delete_session),
        )
        .route("/api/cron/jobs", get(cron::list).post(cron::create))
        .route(
            "/api/cron/jobs/{id}",
            get(cron::get_one).put(cron::update).delete(cron::delete),
        )
        .route("/api/cron/jobs/{id}/pause", post(cron::pause))
        .route("/api/cron/jobs/{id}/resume", post(cron::resume))
        .route("/api/cron/jobs/{id}/trigger", post(cron::trigger))
        .route("/api/cron/jobs/{id}/cancel", post(cron::cancel))
        .route("/api/cron/jobs/{id}/owner", post(cron::set_owner))
        .route("/api/cron/jobs/{id}/owner/accept", post(cron::accept_owner))
        .route("/api/cron/jobs/{id}/runs", get(cron::runs))
        .route("/api/cron/delivery-targets", get(cron::targets))
        .route(
            "/api/cron/hooks/{job}",
            get(hooks::show).post(hooks::open).delete(hooks::close),
        )
        .route("/api/cron/inbox", get(cron::inbox))
        .route("/api/cron/inbox/read", post(cron::inbox_read))
        .route(
            "/api/skills",
            get(skills::list).post(skills::installed_on_host),
        )
        .route("/api/dashboard/plugins/hub", get(plugins::hub))
        .route("/api/dashboard/plugins/catalog", get(plugins::catalog))
        .route(
            "/api/dashboard/plugin-providers",
            get(plugins::providers).put(plugins::set_providers),
        )
        .route(
            "/api/dashboard/agent-plugins/install",
            post(plugins::install),
        )
        .route(
            "/api/dashboard/agent-plugins/{name}",
            get(plugins::get_one).delete(plugins::remove),
        )
        .route("/api/dashboard/agent-plugins/{name}/mod", get(mods::one))
        .route(
            "/api/dashboard/agent-plugins/{name}/mod/panels/consent",
            post(mods::consent).delete(mods::revoke),
        )
        .route(
            "/api/dashboard/agent-plugins/{name}/mod/panels/{id}",
            get(mods::panel),
        )
        .route(
            "/api/dashboard/agent-plugins/{name}/mod/hooks/{index}",
            post(mods::hook_add).delete(mods::hook_remove),
        )
        .route(
            "/api/dashboard/agent-plugins/{name}/enable",
            post(plugins::enable),
        )
        .route(
            "/api/dashboard/agent-plugins/{name}/disable",
            post(plugins::disable),
        )
        .route(
            "/api/dashboard/agent-plugins/{name}/update",
            post(plugins::update),
        )
        .route("/api/dashboard/mods", get(mods::list))
        .route("/api/interface", get(interface::get))
        .route("/api/office/word-styles", get(office::word_styles))
        .route(
            "/api/office/powerpoint-theme",
            get(office::powerpoint_theme),
        )
        .route("/api/office/excel-theme", get(office::excel_theme))
        .route(
            "/api/dashboard/marketplaces",
            get(marketplaces::list).post(marketplaces::add),
        )
        .route(
            "/api/dashboard/marketplaces/{id}",
            axum::routing::delete(marketplaces::remove),
        )
        .route(
            "/api/dashboard/marketplaces/{id}/plugins",
            get(marketplaces::plugins),
        )
        .route(
            "/api/dashboard/marketplaces/{id}/install",
            post(marketplaces::install),
        )
        .route("/api/skills/usage", get(skills_hub::usage))
        .route("/api/skills/curator", get(skills_hub::curator_status))
        .route("/api/skills/curator/run", post(skills_hub::curator_run))
        .route("/api/skills/proposals", get(skills_hub::proposals))
        .route(
            "/api/skills/proposals/{id}/{action}",
            post(skills_hub::proposal_action),
        )
        .route("/api/actions/{name}/status", get(skills_hub::action_status))
        .route("/api/skills/lifecycle", get(skill_lifecycle::list))
        .route("/api/skills/lifecycle/detail", get(skill_lifecycle::detail))
        .route("/api/skills/lifecycle/{action}", post(skill_lifecycle::act))
        .route("/api/skills/toggle", put(skills::toggle))
        .route("/api/skills/delete", post(skills::delete))
        .route("/api/skills/lock", put(skills::installed_on_host))
        .route("/api/skills/content", get(skills::content))
        .route(
            "/api/skills/hub/official",
            get(skills_hub::official).post(skills::hub_absent),
        )
        .route("/api/skills/hub/sources", get(skills_hub::sources))
        .route("/api/skills/hub/search", get(skills_hub::search))
        .route("/api/skills/hub/preview", get(skills_hub::preview))
        .route("/api/skills/hub/scan", get(skills_hub::scan))
        .route("/api/skills/hub/updates", get(skills_hub::updates))
        .route("/api/skills/hub/install", post(skills_hub::install))
        .route("/api/skills/hub/uninstall", post(skills_hub::uninstall))
        .route("/api/skills/hub/update", post(skills_hub::update))
        .route(
            "/api/skills/hub/{*rest}",
            get(skills::hub_absent).post(skills::hub_absent),
        )
        .route(
            "/api/mcp/servers",
            get(mcp::list).post(mcp::add).put(mcp::on_host),
        )
        .route(
            "/api/mcp/servers/{name}",
            put(mcp::replace).delete(mcp::remove),
        )
        .route("/api/mcp/servers/{name}/test", post(mcp::test))
        .route("/api/mcp/servers/{name}/tools", put(mcp::set_server_tools))
        .route("/api/mcp/tools", get(mcp::tools))
        .route("/api/mcp/agent-tools/{profile}", put(mcp::set_agent_tools))
        .route("/api/mcp/servers/{name}/enabled", put(mcp::set_enabled))
        .route("/api/mcp/servers/{name}/approve", post(mcp::approve))
        .route(
            "/api/mcp/servers/{name}/auth",
            post(mcp::auth_start).delete(mcp::auth_sign_out),
        )
        .route(
            "/api/mcp/servers/{name}/oauth",
            get(mcp::oauth_client).put(mcp::set_oauth_client),
        )
        .route(
            "/api/mcp/oauth/flows/{id}",
            get(mcp::flow_status).delete(mcp::flow_cancel),
        )
        .route("/api/mcp/oauth/callback", get(mcp::oauth_callback))
        .route(
            "/api/mcp/oauth/settings",
            get(mcp::oauth_settings).put(mcp::set_oauth_settings),
        )
        .route("/api/connections", get(mcp::connections))
        .route(
            "/api/connections/{name}",
            post(mcp::connect)
                .put(mcp::save_token)
                .delete(mcp::disconnect),
        )
        .route("/api/model-keys", get(model_keys::list))
        .route(
            "/api/model-keys/{provider}",
            axum::routing::put(model_keys::save).delete(model_keys::remove),
        )
        .route("/api/mcp/catalog", get(mcp::catalog))
        .route("/api/mcp/servers/{name}/npm-latest", get(mcp::npm_latest))
        .route("/api/mcp/servers/{name}/npm-update", post(mcp::npm_update))
        .route("/api/mcp/catalog/install", post(mcp::install))
        .route("/api/mcp/npm-install", post(mcp::npm_install))
        .route("/api/mcp/registry", get(mcp::registry))
        .route("/api/mcp/registry/install", post(mcp::registry_install))
        .route("/api/tools/toolsets", get(toolsets::list))
        .route(
            "/api/tools/toolsets/{name}",
            get(toolsets::absent)
                .put(toolsets::forbidden)
                .post(toolsets::forbidden)
                .patch(toolsets::forbidden)
                .delete(toolsets::forbidden),
        )
        .route(
            "/api/tools/toolsets/{name}/{*rest}",
            get(toolsets::absent)
                .put(toolsets::forbidden)
                .post(toolsets::forbidden)
                .patch(toolsets::forbidden)
                .delete(toolsets::forbidden),
        )
}

/// Fallback of every unknown path: FastAPI's `{"detail":"Not Found"}`. (`GET /api/sessions/{id}/
/// mutation-snapshot`, which this server does not serve, has its own « missing route » 404, see
/// [`sessions::mutation_snapshot`]: hermex needs a different text from the one conduit reads.)
pub async fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "detail": "Not Found" })),
    )
        .into_response()
}

/// Wrong method on a known path: FastAPI's `{"detail":"Method Not Allowed"}`.
pub async fn method_not_allowed() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        Json(json!({ "detail": "Method Not Allowed" })),
    )
        .into_response()
}

/// An error response with a fixed body.
pub(crate) enum RestError {
    /// `{"detail": "<message>"}`
    Detail(StatusCode, String),
    /// 422 `{"detail": [{type, loc, msg, input, ctx?}, …]}`
    Validation(Vec<Value>),
}

impl RestError {
    pub(crate) fn bad_request(msg: &str) -> RestError {
        RestError::Detail(StatusCode::BAD_REQUEST, msg.to_owned())
    }
    pub(crate) fn not_found(msg: &str) -> RestError {
        RestError::Detail(StatusCode::NOT_FOUND, msg.to_owned())
    }
    pub(crate) fn internal() -> RestError {
        RestError::Detail(StatusCode::INTERNAL_SERVER_ERROR, "internal error".into())
    }
}

impl IntoResponse for RestError {
    fn into_response(self) -> Response {
        match self {
            // Safety net: an error body never carries a secret of a known form.
            RestError::Detail(status, msg) => {
                let msg = neo_core::redact::redact(&msg);
                (status, Json(json!({ "detail": msg }))).into_response()
            }
            RestError::Validation(errors) => {
                let errors = neo_core::redact::redact_json_with(
                    &Value::Array(errors),
                    &neo_core::redact::redact,
                );
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({ "detail": errors })),
                )
                    .into_response()
            }
        }
    }
}

/// The value to put in an error `input`: the text itself when it is short and
/// made of harmless characters only, `""` otherwise (hostile or huge input is
/// never reflected).
pub(crate) fn echo(raw: &str) -> String {
    if raw.len() <= MAX_ECHO
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        raw.to_owned()
    } else {
        String::new()
    }
}

/// The decoded query string. A repeated parameter yields its LAST value (as
/// FastAPI does for a scalar); percent-decoding is lossy, so invalid UTF-8
/// becomes U+FFFD and fails whatever validation follows.
pub(crate) struct Params {
    pairs: Vec<(String, String)>,
}

impl Params {
    pub(crate) fn parse(raw: Option<&str>) -> Result<Params, RestError> {
        let raw = raw.unwrap_or("");
        if raw.len() > MAX_QUERY {
            return Err(RestError::bad_request("query too long"));
        }
        let decode = |s: &str| {
            percent_decode_str(&s.replace('+', " "))
                .decode_utf8_lossy()
                .into_owned()
        };
        let pairs = raw
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| match p.split_once('=') {
                Some((k, v)) => (decode(k), decode(v)),
                None => (decode(p), String::new()),
            })
            .collect();
        Ok(Params { pairs })
    }

    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.pairs
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Accumulates FastAPI-style validation errors while the parameters are read.
#[derive(Default)]
pub(crate) struct Validator {
    errors: Vec<Value>,
}

impl Validator {
    fn error(&mut self, kind: &str, name: &str, msg: &str, raw: &str, ctx: Option<Value>) {
        let mut e = json!({
            "type": kind,
            "loc": ["query", name],
            "msg": msg,
            "input": echo(raw),
        });
        if let Some(ctx) = ctx {
            e["ctx"] = ctx;
        }
        self.errors.push(e);
    }

    /// An integer parameter with bounds (`ge`, optional `le`); `None` when
    /// absent or invalid (the latter is recorded as an error).
    pub(crate) fn int(&mut self, p: &Params, name: &str, ge: i64, le: Option<i64>) -> Option<i64> {
        let raw = p.get(name)?;
        let t = raw.trim();
        let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
        let parsed = if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            // Beyond i64: saturate, then let the bounds decide (like pydantic's
            // unbounded ints against `le`, or a silent cap).
            Some(t.parse::<i64>().unwrap_or(if t.starts_with('-') {
                i64::MIN
            } else {
                i64::MAX
            }))
        } else {
            None
        };
        let Some(n) = parsed else {
            self.error(
                "int_parsing",
                name,
                "Input should be a valid integer, unable to parse string as an integer",
                raw,
                None,
            );
            return None;
        };
        if n < ge {
            self.error(
                "greater_than_equal",
                name,
                &format!("Input should be greater than or equal to {ge}"),
                raw,
                Some(json!({ "ge": ge })),
            );
            return None;
        }
        if let Some(le) = le.filter(|le| n > *le) {
            self.error(
                "less_than_equal",
                name,
                &format!("Input should be less than or equal to {le}"),
                raw,
                Some(json!({ "le": le })),
            );
            return None;
        }
        Some(n)
    }

    /// A boolean parameter, in pydantic's lax spelling.
    pub(crate) fn boolean(&mut self, p: &Params, name: &str) -> Option<bool> {
        let raw = p.get(name)?;
        match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "t" | "yes" | "y" | "on" => Some(true),
            "0" | "false" | "f" | "no" | "n" | "off" => Some(false),
            _ => {
                self.error(
                    "bool_parsing",
                    name,
                    "Input should be a valid boolean, unable to interpret input",
                    raw,
                    None,
                );
                None
            }
        }
    }

    /// `Err` with every error seen so far, if any.
    pub(crate) fn finish(self) -> Result<(), RestError> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(RestError::Validation(self.errors))
        }
    }
}

pub(crate) fn check_profile(p: &Params) -> Result<(), RestError> {
    check_profile_name(p.get("profile"))
}

/// Profile of a SESSION route (`?profile=` / body `profile`): absent or `all` is every
/// profile (`None`), a name is that profile (`Some`, canonical) when it exists, else a 404.
/// Routes of data that is not per profile yet (skills, tools, MCP, cron) keep
/// [`check_profile`].
pub(crate) fn session_profile(
    app: &AppState,
    name: Option<&str>,
) -> Result<Option<String>, RestError> {
    match name {
        None | Some("all") => Ok(None),
        Some(other) => match neo_store::profile::canonical_profile_name(other) {
            Ok(canon) if app.sessions.profiles.exists(&canon) => Ok(Some(canon)),
            _ => Err(profile_not_found(other)),
        },
    }
}

/// 404 of an unknown profile; the name is echoed only when harmless.
fn profile_not_found(name: &str) -> RestError {
    let shown = echo(name);
    RestError::not_found(&if shown.is_empty() {
        "Profile does not exist.".to_owned()
    } else {
        format!("Profile '{shown}' does not exist.")
    })
}

pub(crate) fn check_profile_name(name: Option<&str>) -> Result<(), RestError> {
    match name {
        None | Some("default") | Some("all") => Ok(()),
        Some(other) => Err(profile_not_found(other)),
    }
}

/// Unix milliseconds to seconds, as the recorded floats.
pub(crate) use crate::clock::ms_to_secs as secs;

#[cfg(test)]
mod redaction_tests {
    use super::*;

    const KEY: &str = "ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5";

    async fn body_of(r: Response) -> String {
        let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        String::from_utf8_lossy(&b).into_owned()
    }

    #[tokio::test]
    async fn an_error_body_never_carries_a_secret_of_a_known_form() {
        let r = RestError::bad_request(&format!("unknown value {KEY} in password=hunter2xyz"))
            .into_response();
        let b = body_of(r).await;
        assert!(!b.contains("Ab3dE5") && !b.contains("hunter2xyz"), "{b}");
        let r = RestError::Validation(vec![json!({"type": "x", "input": KEY, "msg": "bad"})])
            .into_response();
        let b = body_of(r).await;
        assert!(!b.contains("Ab3dE5") && b.contains("bad"), "{b}");
        let b = body_of(RestError::not_found("session not found").into_response()).await;
        assert!(b.contains("session not found"));
    }
}
