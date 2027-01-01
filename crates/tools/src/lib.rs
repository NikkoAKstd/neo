//! neo-tools: wire protocol shared with the tool daemon, and the server-side
//! client and proxy tools.

pub mod browser;
pub mod clock;
pub mod desktop;
pub mod image_api;
#[cfg(unix)]
pub mod netprobe;
pub use neo_core::outbound;
pub mod stt_api;
pub mod tts_api;
pub mod video_api;
pub mod web_fetch;
pub mod web_search;
pub mod wire;
pub mod x_search;

#[cfg(unix)]
pub mod agent_pods;
#[cfg(unix)]
pub mod bytes_client;
#[cfg(unix)]
pub mod cli_tool;
#[cfg(unix)]
pub mod client;
#[cfg(unix)]
pub mod code;
#[cfg(unix)]
pub mod daemon;
#[cfg(unix)]
pub mod engine_client;
/// Definitions, references and syntax errors of a project (`code_intel`).
#[cfg(unix)]
pub mod intel;
#[cfg(unix)]
pub mod link;
#[cfg(unix)]
pub mod local;
#[cfg(unix)]
pub mod mcp_client;
#[cfg(unix)]
mod own_folder;
#[cfg(unix)]
pub mod provision;
pub mod proxy;
pub mod sandbox;
#[cfg(target_os = "linux")]
pub mod share;

/// En-têtes fixes d'un provider en `HeaderMap` ; les noms ou valeurs invalides sont ignorés.
pub fn extra_headers(list: &[(String, String)]) -> reqwest::header::HeaderMap {
    let mut map = reqwest::header::HeaderMap::new();
    for (k, v) in list {
        if let (Ok(k), Ok(v)) = (
            reqwest::header::HeaderName::from_bytes(k.as_bytes()),
            reqwest::header::HeaderValue::from_str(v),
        ) {
            map.insert(k, v);
        }
    }
    map
}
