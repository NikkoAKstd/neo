//! Nom d'un outil MCP offert au modèle : règle d'upstream
//! (`tools/mcp_tool_schema.py`, `mcp_prefixed_tool_name`).

use sha2::{Digest, Sha256};

use super::MCP_TOOL_NAME_MAX;

const HASH_HEX: usize = 8;

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `mcp__<serveur>__<outil>` (tout caractère hors `[A-Za-z0-9_]` devient `_`) ; au-delà de
/// 64 caractères : coupé et suffixé de `_` + 8 hex du SHA-256 du nom complet (stable).
pub fn mcp_tool_name(server: &str, tool: &str) -> String {
    let full = format!("mcp__{}__{}", sanitize(server), sanitize(tool));
    if full.len() <= MCP_TOOL_NAME_MAX {
        return full;
    }
    let digest = Sha256::digest(full.as_bytes());
    let hex: String = digest
        .iter()
        .take(HASH_HEX / 2)
        .map(|b| format!("{b:02x}"))
        .collect();
    let suffix = format!("_{hex}");
    // ASCII seulement après assainissement : la coupe tombe sur une frontière.
    format!("{}{suffix}", &full[..MCP_TOOL_NAME_MAX - suffix.len()])
}
