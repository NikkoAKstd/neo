//! neo-plugins : système de plugins de neo, port de celui de hermes-agent v0.23.1.
//!
//! Manifest (`plugin.yaml` v1/v2, `plugin.json` portable « Agent Plugins v1 »), découverte,
//! précédence des sources, ordre de chargement. Règle de lecture d'upstream, « warn, never fail » :
//! un manifest ou un composant invalide n'arrête jamais la découverte des autres ; le problème est
//! rapporté comme [`Diagnostic`] (au lieu d'un journal global), ce qui le rend testable.
//!
//! Ce crate ne dépend ni de `neo-server` ni de `neo-cli` (test d'architecture) et n'exécute
//! aucun code de plugin : il lit des fichiers.

mod activation;
mod capabilities;
mod capstate;
mod diag;
mod discovery;
mod doctor;
mod error;
mod fsutil;
mod gate;
mod git;
mod install;
mod jsonout;
mod listing;
mod manifest;
mod order;
mod portable;
mod probe;
mod pyval;
mod remove;
mod report;
mod scan;
mod selection;
mod settings;
mod source;
mod state;
mod tree;
mod validate;
mod version;

pub use activation::{
    apply_activation, discover_all_plugins, find_plugin_entry, forget_plugin_config,
    plugin_aliases, ForgetResult,
};
pub use capabilities::{
    capability_set_hash, parse_declared_capabilities, CapabilitySpec, CAPABILITY_REGISTRY,
};
pub use capstate::{
    consent_hash, declared_set_changed, granted_capabilities, pending_capabilities,
    plugin_capability_granted, CONSENT_KEY, GRANTED_KEY,
};
pub use diag::{Diagnostic, Diagnostics, Level};
pub use discovery::{
    collect_directory_manifests, is_skipped_plugin_dir, project_plugins_enabled,
    resolve_manifest_winners, scan_directory, scan_directory_with, DiscoveryRoots, ScanOptions,
    BUNDLED_EXCLUDED_CATEGORIES, FOREIGN_HARNESS_MANIFEST_DIRS,
};
pub use doctor::{doctor_plugin, resolve_plugin_path, DoctorReport, FindingLevel};
pub use error::{FailureClass, InstallError};
pub use gate::{
    default_on, gate_manifest, plugin_status, plugins_in_both_lists, GateAction, ManifestGate,
    RemovalCheck, Status, IN_BOTH_LISTS,
};
pub use git::{
    clone_plugin_repo, git_head_revision, git_resolve_commit, noninteractive_git_env,
    resolve_git_executable, run_git, safe_git_error, scrub_cloned_origin, verify_checked_out,
    GitError, GitOutput,
};
pub use install::{
    copy_example_files, fail_next_record_write_for_tests, install_plugin, write_install_metadata,
    InstallEnv, InstallOptions, InstallOutcome, RemovalProbe,
};
pub use jsonout::to_python_json;
pub use listing::{list_json, list_rows, plain_line, read_install_metadata, ListFilters, ListRow};
pub use manifest::{
    manifest_key, parse_manifest_file, parse_manifest_text, validate_config_schema, Dependency,
    Kind, PluginManifest, Source, SUPPORTED_MANIFEST_VERSION, VALID_PLUGIN_KINDS,
};
pub use order::resolve_plugin_load_order;
pub use portable::{
    discover_mcp, load_agent_plugin, manifest_config_schema, manifest_neo_extension,
    portable_mcp_server_name, portable_plugin_manifest, read_agent_plugin_manifest,
    AgentPluginDiagnostic, AgentPluginError, AgentPluginPackage, AgentPluginSkill,
    ServerDeclaration, MCP_SCHEMA_V1, NEO_EXTENSION, PLUGIN_SCHEMA_V1,
};
pub use probe::has_enabled_portable_mcp;
pub use remove::{
    purge_plugin_records, remove_user_plugin, RemoveError, RemoveResult, INSTALL_METADATA_FILE,
};
pub use report::{
    capabilities_text, capability_rows, details_text, plugin_details, unknown_plugin_message,
    CapabilityRow, PluginDetails,
};
pub use scan::{ScanFinding, ScanOutcome, ScanVerdict, TreeScanner};
pub use selection::{
    activate_key, forget_plugin, read_config_doc, read_selection, Selection, SelectionError,
};
pub use settings::{
    get_plugin_setting, plugin_relative_segments, save_plugin_setting, SettingsError,
};
pub use source::{
    canonical_source, insecure_scheme, normalize_exact_revision, repo_name_from_url,
    resolve_git_url, resolve_subdir_within, sanitize_plugin_name, scrub_git_url,
};
pub use state::{PluginState, StateError, STATE_QUOTA_BYTES};
pub use tree::{check_tree, ensure_tree_readable, MAX_FILES, MAX_FILE_BYTES, MAX_TOTAL_BYTES};
pub use validate::{validate_plugin_dir, ValidationReport};
pub use version::{requires_neo_error, running_neo_version, version_satisfies};
