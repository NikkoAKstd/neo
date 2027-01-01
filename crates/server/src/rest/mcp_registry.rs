//! Registre officiel des serveurs MCP (`registry.modelcontextprotocol.io`) : recherche et
//! installation de serveurs **distants** (https). Le contenu du registre est écrit par des tiers
//! et n'est pas vérifié : on ne s'en sert que comme d'une donnée.
//!
//! - l'installation relit l'entrée **au registre, par son nom** : le client n'envoie jamais
//!   l'URL ni les en-têtes qui seront écrits dans `config.yaml` ;
//! - un serveur n'est installable que si son URL n'a pas de variable et si chaque en-tête
//!   demandé est un secret `${NOM}` (la valeur reste dans le `.env` du serveur) ; sinon la ligne
//!   est rendue avec `installable: false` et la raison ;
//! - les paquets (npm, PyPI, Docker…) sont ignorés : ils lanceraient un programme sur l'hôte ;
//! - `NEO_MCP_REGISTRY_URL` change l'adresse du registre (miroir interne, tests) ; vide, le
//!   registre est désactivé.

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::{json, Map, Value};

const DEFAULT_BASE: &str = "https://registry.modelcontextprotocol.io";
const MAX_BYTES: usize = 2 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
/// Pages de 100 lues au plus pour remplir une page de résultats (beaucoup d'entrées n'ont que des paquets).
const MAX_UPSTREAM_PAGES: usize = 4;
pub(crate) const MAX_LIMIT: usize = 50;

pub(crate) enum RegistryError {
    Disabled,
    Unreachable,
    NotFound,
}

pub(crate) fn base_url() -> Option<String> {
    match std::env::var("NEO_MCP_REGISTRY_URL") {
        Ok(v) if v.trim().is_empty() => None,
        Ok(v) => Some(v.trim().trim_end_matches('/').to_owned()),
        Err(_) => Some(DEFAULT_BASE.to_owned()),
    }
}

fn client() -> Result<reqwest::Client, RegistryError> {
    neo_core::outbound::client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(TIMEOUT)
        .user_agent(concat!("neo/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| RegistryError::Unreachable)
}

async fn get_json(url: &str, query: &[(&str, String)]) -> Result<Value, RegistryError> {
    let mut resp = client()?
        .get(url)
        .query(query)
        .header("accept", "application/json")
        .send()
        .await
        .map_err(|_| RegistryError::Unreachable)?;
    if resp.status().as_u16() == 404 {
        return Err(RegistryError::NotFound);
    }
    if !resp.status().is_success() {
        return Err(RegistryError::Unreachable);
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| RegistryError::Unreachable)? {
        if body.len() + chunk.len() > MAX_BYTES {
            return Err(RegistryError::Unreachable);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| RegistryError::Unreachable)
}

/// Un en-tête `Authorization: Bearer {cle}` du registre devient `Bearer ${CLE}`.
fn header_template(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = raw;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let end = after.find('}')?;
        let var: String = after[..end]
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect();
        if var.is_empty() || var.len() > 64 || var.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        out.push_str(&format!("${{{var}}}"));
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    neo_store::config::only_secret_refs(&out).then_some(out)
}

/// Ce qui sera écrit dans `config.yaml` pour une entrée du registre.
pub(crate) struct Plan {
    pub url: String,
    pub headers: Map<String, Value>,
    pub env: Vec<String>,
}

/// Le remote https que Neo sait utiliser, et ce qu'il faut pour l'installer.
fn plan_of(server: &Value) -> Result<Plan, &'static str> {
    let remotes = server.get("remotes").and_then(Value::as_array);
    let Some(remote) = remotes.and_then(|r| {
        r.iter().find(|x| {
            matches!(
                x.get("type").and_then(Value::as_str),
                Some("streamable-http") | Some("sse")
            )
        })
    }) else {
        return Err("no remote server (the entry is a package to run locally)");
    };
    let url = remote.get("url").and_then(Value::as_str).unwrap_or("");
    if !url.starts_with("https://") {
        return Err("the remote server is not served over https");
    }
    if url.contains('{')
        || remote
            .get("variables")
            .is_some_and(|v| v.as_object().is_some_and(|o| !o.is_empty()))
    {
        return Err("the address has variables to fill in: add it by hand");
    }
    let mut headers = Map::new();
    let mut env = Vec::new();
    for h in remote
        .get("headers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = h.get("name").and_then(Value::as_str).unwrap_or("");
        let value = h.get("value").and_then(Value::as_str).unwrap_or("");
        if name.is_empty()
            || !h
                .get("isRequired")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            continue;
        }
        let Some(tpl) = header_template(value) else {
            return Err("a required header is not a secret: add it by hand");
        };
        let mut r = tpl.as_str();
        while let Some(i) = r.find("${") {
            if let Some(j) = r[i..].find('}') {
                env.push(r[i + 2..i + j].to_owned());
                r = &r[i + j + 1..];
            } else {
                break;
            }
        }
        headers.insert(name.to_owned(), json!(tpl));
    }
    Ok(Plan {
        url: url.to_owned(),
        headers,
        env,
    })
}

impl Plan {
    pub(crate) fn config_entry(&self, oauth: bool) -> Value {
        let mut v = json!({ "url": self.url });
        if !self.headers.is_empty() {
            v["headers"] = Value::Object(self.headers.clone());
        } else if oauth {
            v["auth"] = json!("oauth");
        }
        v
    }
}

/// Nom de serveur local proposé pour un nom du registre (`io.github.x/mon-serveur` : `mon-serveur`).
pub(crate) fn local_name(registry_name: &str) -> String {
    let last = registry_name.rsplit('/').next().unwrap_or(registry_name);
    let mut s: String = last
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    s = s.trim_matches(|c| c == '-' || c == '_').to_owned();
    s.truncate(32);
    if !s.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit()) {
        s.insert(0, 's');
        s.truncate(32);
    }
    s
}

fn short(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        s.to_owned()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

fn web_url(v: Option<&Value>) -> Value {
    match v.and_then(Value::as_str) {
        Some(u) if u.starts_with("https://") && u.len() <= 300 => json!(u),
        _ => Value::Null,
    }
}

/// La ligne rendue à l'écran pour une entrée du registre ; `None` si ce n'est pas un serveur distant.
pub(crate) fn row_of(entry: &Value, installed: &BTreeSet<String>) -> Option<Value> {
    let server = entry.get("server")?;
    let name = server.get("name").and_then(Value::as_str)?;
    let status = entry
        .pointer("/_meta/io.modelcontextprotocol.registry~1official/status")
        .and_then(Value::as_str)
        .unwrap_or("active");
    if status != "active" {
        return None;
    }
    let remote_exists = server
        .get("remotes")
        .and_then(Value::as_array)
        .is_some_and(|r| !r.is_empty());
    if !remote_exists {
        return None;
    }
    let plan = plan_of(server);
    let title = server
        .get("title")
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| name.rsplit('/').next().unwrap_or(name));
    let local = local_name(name);
    let (auth_type, required_env, installable, reason) = match &plan {
        Ok(p) if p.headers.is_empty() => ("open", vec![], true, Value::Null),
        Ok(p) => ("token", p.env.clone(), true, Value::Null),
        Err(why) => ("unknown", vec![], false, json!(why)),
    };
    let host = plan
        .as_ref()
        .ok()
        .map(|p| p.url.clone())
        .or_else(|| {
            server
                .pointer("/remotes/0/url")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .and_then(|u| {
            u.strip_prefix("https://")
                .map(|r| r.split('/').next().unwrap_or("").to_owned())
        })
        .unwrap_or_default();
    Some(json!({
        "registry_name": name,
        "local_name": local,
        "title": short(title, 80),
        "description": short(server.get("description").and_then(Value::as_str).unwrap_or(""), 300),
        "version": server.get("version").and_then(Value::as_str).unwrap_or(""),
        "host": host,
        "auth_type": auth_type,
        "required_env": required_env,
        "installable": installable,
        "reason": reason,
        "website_url": web_url(server.get("websiteUrl").or_else(|| server.pointer("/repository/url"))),
        "installed": installed.contains(&local),
    }))
}

pub(crate) struct Page {
    pub rows: Vec<Value>,
    pub next_cursor: Option<String>,
}

/// `GET /v0/servers?search=&version=latest` : jusqu'à `limit` serveurs distants.
pub(crate) async fn search(
    q: &str,
    cursor: Option<&str>,
    limit: usize,
    installed: &BTreeSet<String>,
) -> Result<Page, RegistryError> {
    let base = base_url().ok_or(RegistryError::Disabled)?;
    let limit = limit.clamp(1, MAX_LIMIT);
    let mut cursor = cursor.map(str::to_owned);
    let mut rows: Vec<Value> = Vec::new();
    for _ in 0..MAX_UPSTREAM_PAGES {
        let mut query = vec![
            ("version", "latest".to_owned()),
            ("limit", "100".to_owned()),
        ];
        if !q.is_empty() {
            query.push(("search", q.to_owned()));
        }
        if let Some(c) = &cursor {
            query.push(("cursor", c.clone()));
        }
        let doc = get_json(&format!("{base}/v0/servers"), &query).await?;
        let items = doc
            .get("servers")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        cursor = doc
            .pointer("/metadata/nextCursor")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .map(str::to_owned);
        for it in &items {
            if let Some(r) = row_of(it, installed) {
                if !rows
                    .iter()
                    .any(|x| x["registry_name"] == r["registry_name"])
                {
                    rows.push(r);
                }
            }
        }
        if rows.len() >= limit || cursor.is_none() {
            break;
        }
    }
    // Plus que demandé : on ne coupe pas au milieu d'une page upstream (le curseur reprend après elle).
    Ok(Page {
        rows,
        next_cursor: cursor,
    })
}

/// L'entrée courante d'un serveur du registre, relue par son nom.
pub(crate) async fn fetch_plan(registry_name: &str) -> Result<(String, Plan), RegistryError> {
    let base = base_url().ok_or(RegistryError::Disabled)?;
    let enc: String = registry_name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    let doc = get_json(&format!("{base}/v0/servers/{enc}/versions/latest"), &[]).await?;
    let server = doc.get("server").ok_or(RegistryError::Unreachable)?;
    // Le nom relu doit être celui demandé : le registre ne peut pas nous renvoyer un autre serveur.
    if server.get("name").and_then(Value::as_str) != Some(registry_name) {
        return Err(RegistryError::NotFound);
    }
    let title = server
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(registry_name)
        .to_owned();
    let plan = plan_of(server).map_err(|_| RegistryError::NotFound)?;
    Ok((title, plan))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(remote: Value) -> Value {
        json!({"server": {"name": "io.github.acme/Mon Serveur", "description": "d", "version": "1.0.0",
            "remotes": [remote]}, "_meta": {"io.modelcontextprotocol.registry/official": {"status": "active"}}})
    }

    #[test]
    fn local_names_are_valid_server_names() {
        for n in [
            "io.github.acme/Mon Serveur",
            "ai.x/--",
            "a/9lives",
            "x/éé",
            &format!("a/{}", "b".repeat(80)),
        ] {
            assert!(neo_store::config::valid_mcp_name(&local_name(n)), "{n}");
        }
        assert_eq!(local_name("io.github.acme/Mon Serveur"), "mon-serveur");
    }

    #[test]
    fn an_open_remote_is_installable() {
        let r = row_of(
            &entry(json!({"type": "streamable-http", "url": "https://a.example/mcp"})),
            &BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(r["installable"], true);
        assert_eq!(r["auth_type"], "open");
        assert_eq!(r["host"], "a.example");
    }

    #[test]
    fn a_secret_header_becomes_an_env_reference() {
        let e = entry(
            json!({"type": "streamable-http", "url": "https://a.example/mcp", "headers": [
            {"name": "Authorization", "value": "Bearer {smithery_api_key}", "isRequired": true, "isSecret": true}]}),
        );
        let plan = plan_of(&e["server"]).unwrap();
        assert_eq!(plan.headers["Authorization"], "Bearer ${SMITHERY_API_KEY}");
        assert_eq!(plan.env, ["SMITHERY_API_KEY"]);
        let v = plan.config_entry(true);
        assert!(v.get("auth").is_none(), "a token entry is never oauth");
        let parsed: neo_store::config::McpServerEntry = serde_json::from_value(v).unwrap();
        neo_store::config::validate_mcp_server("x", &parsed, false).unwrap();
    }

    #[test]
    fn what_cannot_be_installed_safely_says_why() {
        for remote in [
            json!({"type": "streamable-http", "url": "http://a.example/mcp"}),
            json!({"type": "streamable-http", "url": "https://{tenant}.example/mcp", "variables": {"tenant": {}}}),
            json!({"type": "streamable-http", "url": "https://a.example/mcp", "headers": [
                {"name": "X-Mode", "value": "fixed-literal", "isRequired": true}]}),
            json!({"type": "websocket", "url": "https://a.example/mcp"}),
        ] {
            let r = row_of(&entry(remote.clone()), &BTreeSet::new()).unwrap();
            assert_eq!(r["installable"], false, "{remote}");
            assert!(r["reason"].is_string());
        }
    }

    #[test]
    fn packages_only_and_inactive_entries_are_left_out() {
        let pkg =
            json!({"server": {"name": "a/b", "packages": [{"registryType": "npm"}]}, "_meta": {}});
        assert!(row_of(&pkg, &BTreeSet::new()).is_none());
        let mut gone = entry(json!({"type": "streamable-http", "url": "https://a.example/mcp"}));
        gone["_meta"]["io.modelcontextprotocol.registry/official"]["status"] = json!("deleted");
        assert!(row_of(&gone, &BTreeSet::new()).is_none());
    }
}
