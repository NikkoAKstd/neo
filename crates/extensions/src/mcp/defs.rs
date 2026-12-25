//! Définition résolue d'un serveur MCP et son empreinte.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::redact;

/// Comment joindre le serveur. Les valeurs (en-têtes, `env`, arguments) sont **résolues**
/// (secrets compris) : `Debug` n'en montre que les clés.
#[derive(Clone, PartialEq, Eq)]
pub enum McpTransportKind {
    Http {
        url: String,
        headers: BTreeMap<String, String>,
    },
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
}

impl fmt::Debug for McpTransportKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // L'URL peut porter une requête ou un `userinfo` : seul son schéma est montré.
            McpTransportKind::Http { headers, .. } => f
                .debug_struct("Http")
                .field("headers", &headers.keys().collect::<Vec<_>>())
                .finish_non_exhaustive(),
            McpTransportKind::Stdio {
                command, args, env, ..
            } => f
                .debug_struct("Stdio")
                .field("command", command)
                .field("args", &args.len())
                .field("env", &env.keys().collect::<Vec<_>>())
                .finish(),
        }
    }
}

/// Un serveur de `mcp_servers`, prêt pour le pool.
#[derive(Clone)]
pub struct McpServerDef {
    pub name: String,
    pub transport: McpTransportKind,
    /// Valeur de `enabled` du fichier (l'activation effective est [`super::McpEnablement`]).
    pub enabled_default: bool,
    pub require_approval: bool,
    /// Délai d'un `tools/call`.
    pub timeout: Duration,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    /// [`config_hash`] de la définition **non résolue**.
    pub config_hash: String,
    /// Valeurs résolues des secrets : toute erreur ou sortie en est expurgée.
    pub secrets: Vec<String>,
    /// Entrée invalide ou secret introuvable : le serveur est indisponible avec ce texte.
    pub error: Option<String>,
    /// `auth: oauth` : le jeton vient du gestionnaire OAuth du serveur hôte et
    /// l'en-tête `Authorization` est posé à chaque requête HTTP.
    pub oauth: bool,
    /// Le serveur peut demander des informations à l'utilisateur (`elicitation/create`).
    pub elicitation: bool,
    /// Le serveur peut demander une complétion au modèle (`sampling/createMessage`).
    pub sampling: bool,
}

impl McpServerDef {
    pub fn is_stdio(&self) -> bool {
        matches!(self.transport, McpTransportKind::Stdio { .. })
    }

    /// Une définition venue d'un plugin : l'approbation par appel est forcée et le serveur ne
    /// peut ni utiliser OAuth, ni élicitation, ni sampling (seul l'humain, dans son propre
    /// `mcp_servers`, le déclare).
    pub fn restricted_to_plugin(mut self) -> Self {
        self.require_approval = true;
        self.oauth = false;
        self.elicitation = false;
        self.sampling = false;
        self
    }
}

impl fmt::Debug for McpServerDef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpServerDef")
            .field("name", &self.name)
            .field("transport", &self.transport)
            .field("enabled_default", &self.enabled_default)
            .field("require_approval", &self.require_approval)
            .field("timeout", &self.timeout)
            .field("include", &self.include)
            .field("exclude", &self.exclude)
            .field("config_hash", &self.config_hash)
            .field("secrets", &self.secrets.len())
            .field("oauth", &self.oauth)
            .field("elicitation", &self.elicitation)
            .field("sampling", &self.sampling)
            .field(
                "error",
                &self.error.as_deref().map(|e| redact(e, &self.secrets)),
            )
            .finish()
    }
}

/// SHA-256 hexadécimal (minuscules) du JSON canonique (clés d'objet triées, sans espace)
/// de la définition **non résolue** : une rotation de secret ne périme pas le cache.
pub fn config_hash(canonical_json: &Value) -> String {
    let mut out = String::new();
    canonical(canonical_json, &mut out);
    Sha256::digest(out.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Écriture canonique, indépendante de l'ordre d'insertion (`preserve_order` ou non).
fn canonical(v: &Value, out: &mut String) {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                canonical(&m[k], out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(x, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}
