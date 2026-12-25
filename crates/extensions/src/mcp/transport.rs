//! Trait de transport et analyse bornée d'un message.

use async_trait::async_trait;
use serde_json::Value;

use super::{McpError, MCP_MAX_JSON_DEPTH, MCP_MAX_MESSAGE_BYTES};

/// Un tuyau de messages JSON-RPC entiers. `send` d'une requête peut attendre sa réponse
/// (HTTP), qui est alors livrée par `recv` ; `recv` rend `Closed` à la fin.
///
/// Contrat de `recv` : toute `Err` signifie la fin de la connexion (le client échoue alors
/// toutes ses requêtes en attente). Un message illisible ou trop gros isolé doit être jeté
/// (et compté) par le transport, jamais rendu en `Err`.
#[async_trait]
pub trait McpTransport: Send + Sync {
    async fn send(&self, msg: Value) -> Result<(), McpError>;
    async fn recv(&self) -> Result<Value, McpError>;
    async fn close(&self);
    /// Vrai pour stdio (la version `2024-11-05` n'y est acceptée que là).
    fn is_stdio(&self) -> bool {
        false
    }
}

/// Analyse un message reçu : taille ≤ [`MCP_MAX_MESSAGE_BYTES`] (`TooLarge`), UTF-8,
/// profondeur ≤ [`MCP_MAX_JSON_DEPTH`] vérifiée avant `serde_json` (pas de récursion
/// profonde sur une entrée hostile).
pub fn parse_message(bytes: &[u8]) -> Result<Value, McpError> {
    if bytes.len() > MCP_MAX_MESSAGE_BYTES {
        return Err(McpError::TooLarge);
    }
    if std::str::from_utf8(bytes).is_err() {
        return Err(McpError::Protocol("message is not valid UTF-8".into()));
    }
    if !depth_within(bytes, MCP_MAX_JSON_DEPTH) {
        return Err(McpError::Protocol("JSON nested too deeply".into()));
    }
    serde_json::from_slice(bytes).map_err(|_| McpError::Protocol("invalid JSON message".into()))
}

/// Profondeur des `[`/`{` hors chaînes ≤ `max`.
fn depth_within(bytes: &[u8], max: usize) -> bool {
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    for &b in bytes {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'[' | b'{' => {
                depth += 1;
                if depth > max {
                    return false;
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    true
}

/// Taille sérialisée d'une valeur, sans l'allouer.
pub(crate) fn serialized_len(v: &Value) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut c = Count(0);
    let _ = serde_json::to_writer(&mut c, v);
    c.0
}
