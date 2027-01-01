//! Client MCP minimal maison : `initialize`, `notifications/initialized`,
//! `tools/list` (pagination), `tools/call`, `ping`. Aucune capacité cliente : toute
//! requête du serveur reçoit `-32601`. Transports derrière [`McpTransport`] : HTTP
//! « streamable » ici ([`HttpTransport`]), stdio par le démon MCP (lanceur du serveur).
//! Au-dessus : [`McpPool`] (démarrage paresseux, `max_live`, inactivité) et les outils
//! `mcp__…` ([`McpDynamicTools`]).
//!
//! Tout ce qui vient du serveur MCP est une donnée non fiable : messages bornés
//! ([`MCP_MAX_MESSAGE_BYTES`]), profondeur JSON bornée à l'analyse, corps HTTP bornés,
//! listes bornées, chaînes d'erreur du serveur coupées. Les erreurs ne portent jamais
//! d'en-tête ni d'URL ; l'appelant les passe en plus par [`redact`].

mod client;
mod content;
mod defs;
mod elicit;
mod health;
mod http;
mod naming;
mod osv;
mod pool;
mod sampling;
mod schema_guard;
mod tool;
mod transport;

pub use client::{ClientCaps, McpClient, McpToolInfo, ServerCall, ServerRequests};
pub use content::{render_call_result, McpCallResult, NOTE};
pub use defs::{config_hash, McpServerDef, McpTransportKind, ToolGrant};
pub use elicit::{parse_elicitation, ElicitField, ElicitForm, ElicitKind, ElicitRefusal};
pub use health::{Health, HealthInfo, HealthSettings, McpObserver, DEGRADED_AFTER, LAST_ERROR_MAX};
pub use http::{http_client, HttpTransport, McpAuth};
pub use naming::mcp_tool_name;
pub use osv::{
    infer_ecosystem, parse_npm_package, parse_package_from_args, parse_pypi_package, OnError,
    OsvChecker, OsvOutcome, OSV_ENDPOINT,
};
pub use pool::{
    FrozenReport, LiveServer, McpEnablement, McpLauncher, McpPool, McpToolCache, PoolSettings,
    MCP_ACQUIRE_QUEUE, MCP_CLOSE_GRACE, MCP_FROZEN_DESCRIPTION_MAX, MCP_RESTARTS,
    MCP_RESTART_WINDOW, MCP_SHUTDOWN_GRACE,
};
pub use sampling::{parse_sampling, SamplingLimiter, SamplingRequest, SamplingSettings};
pub use schema_guard::{tool_fingerprint, Drift, DriftKind, ToolPins};
pub use tool::{not_granted, McpDynamicTools, McpGate, McpHost, McpTool, MCP_APPROVAL_COMMAND_MAX};
pub use transport::{parse_message, McpTransport};

pub use neo_core::{
    MCP_DEFAULT_SCHEMA_BYTES_PER_SESSION, MCP_MAX_SCHEMA_BYTES_PER_SESSION,
    MCP_MAX_SCHEMA_BYTES_PER_TOOL,
};

/// Un message JSON-RPC, sérialisé, au plus (960 Kio).
pub const MCP_MAX_MESSAGE_BYTES: usize = 983_040;
/// Un corps de réponse HTTP (JSON ou flux SSE entier), au plus.
pub const MCP_HTTP_MAX_BODY: usize = 2 * 1024 * 1024;
/// Sortie rendue d'un appel d'outil, au plus (début et fin gardés).
pub const MCP_OUTPUT_MAX_BYTES: usize = 51_200;
/// Outils gardés par serveur.
pub const MCP_MAX_TOOLS_PER_SERVER: usize = 64;
/// Longueur d'un nom `mcp__<serveur>__<outil>`.
pub const MCP_TOOL_NAME_MAX: usize = 64;
/// Fin de stderr gardée d'un processus MCP (démon).
pub const MCP_STDERR_TAIL: usize = 8192;
/// Version du protocole demandée à l'initialisation.
pub const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
/// Serveurs MCP configurés, au plus.
pub const MCP_MAX_SERVERS: usize = 16;
/// Pages de `tools/list` suivies, au plus (un curseur sans fin s'arrête là).
pub const MCP_MAX_TOOL_PAGES: usize = 10;
/// Profondeur d'imbrication JSON acceptée à l'analyse d'un message.
pub const MCP_MAX_JSON_DEPTH: usize = 64;

/// Erreurs du client MCP. Les affichages sont des textes d'API (exacts).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum McpError {
    #[error("2 MCP servers are already running; try again later")]
    Busy,
    #[error("MCP server '{0}' is disabled")]
    Disabled(String),
    #[error("MCP server '{0}' not found")]
    Unknown(String),
    #[error("MCP server unavailable: {0}")]
    Unavailable(String),
    #[error("MCP {0} timed out")]
    Timeout(&'static str),
    #[error("MCP protocol error: {0}")]
    Protocol(String),
    #[error("MCP server error {code}: {message}")]
    Remote { code: i64, message: String },
    #[error("MCP connection closed")]
    Closed,
    #[error("MCP message too large")]
    TooLarge,
    /// L'appel a été annulé par l'appelant (`notifications/cancelled` envoyé).
    #[error("MCP call interrupted")]
    Cancelled,
}

/// Remplace dans `text` chaque valeur secrète d'au moins 4 caractères par `***` (les plus
/// longues d'abord : un secret qui en contient un autre est masqué entier). Un début de
/// secret d'au moins 4 caractères en fin de texte (avant un `…` de coupe éventuel) est
/// masqué aussi : une coupe faite avant l'expurgation ne laisse pas de fragment.
/// Les formes encodées (pourcent, base64) ne sont pas reconnues.
pub fn redact(text: &str, secrets: &[String]) -> String {
    let mut keep: Vec<&String> = secrets.iter().filter(|s| s.chars().count() >= 4).collect();
    keep.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let mut out = text.to_string();
    for s in &keep {
        if out.contains(s.as_str()) {
            out = out.replace(s.as_str(), "***");
        }
    }
    let (body, ellipsis) = match out.strip_suffix('…') {
        Some(b) => (b.to_string(), "…"),
        None => (out.clone(), ""),
    };
    for s in &keep {
        // Préfixes stricts du plus long au plus court (4 caractères au moins).
        let ends: Vec<usize> = s.char_indices().map(|(i, _)| i).skip(4).collect();
        if let Some(&end) = ends.iter().rev().find(|&&e| body.ends_with(&s[..e])) {
            return format!("{}***{ellipsis}", &body[..body.len() - end]);
        }
    }
    out
}

/// Coupe une chaîne venue du serveur (message d'erreur, version) à `max` octets.
pub(crate) fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// Between the name of a server and the person whose connection it is (`github@<key>`): a server name has no `@`.
pub const INSTANCE_MARK: char = '@';

/// The server a connection name belongs to.
pub fn base_name(name: &str) -> &str {
    name.split(INSTANCE_MARK).next().unwrap_or(name)
}
