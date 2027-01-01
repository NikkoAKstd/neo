//! `neo doctor --network`: every host neo needs with this configuration, what uses it and which part
//! connects, then, for each, how far a connection goes (name, connection, certificate). Nothing
//! beyond the TLS handshake is sent: no key, no request, no cost.

use std::collections::BTreeMap;
use std::path::Path;

use futures::StreamExt;
use neo_core::netpolicy::InternalService;
use neo_store::config::{is_engine_kind, Config};
use neo_tools::client::ToolClient;
use neo_tools::mcp_client::McpDaemonClient;
use neo_tools::netprobe::{Probe, Step, Wire, CHECK, PATIENCE};
use serde::Serialize;

/// Which process opens the connection: their firewalls may differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Server,
    /// The agent's commands (tool daemon).
    Tools,
    /// The stdio MCP servers (MCP daemon).
    Mcp,
}

impl Origin {
    pub fn name(self) -> &'static str {
        match self {
            Origin::Server => "server",
            Origin::Tools => "tools",
            Origin::Mcp => "mcp",
        }
    }
}

/// One host the configuration needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Need {
    pub from: Origin,
    pub host: String,
    pub port: u16,
    pub wire: Wire,
    /// The features that need it.
    pub uses: Vec<String>,
    /// `deployment.private_hosts` names it: a public address is a failure.
    pub must_private: bool,
    /// A declared internal service: every address must be in its range (`tools.network.internal`).
    #[serde(skip)]
    pub internal: Option<InternalService>,
}

#[derive(Default)]
struct Needs(BTreeMap<(Origin, String, u16), (Wire, Vec<String>)>);

impl Needs {
    fn add(&mut self, from: Origin, host: &str, port: u16, wire: Wire, used_by: &str) {
        let host = host.trim().to_ascii_lowercase();
        if host.is_empty() {
            return;
        }
        let e = self
            .0
            .entry((from, host, port))
            .or_insert((wire, Vec::new()));
        if !e.1.iter().any(|u| u == used_by) {
            e.1.push(used_by.to_owned());
        }
    }

    /// The host and port of `url` (`https://`, `wss://`, `http://`).
    fn url(&mut self, from: Origin, url: &str, used_by: &str) {
        let Ok(u) = url::Url::parse(url) else { return };
        let Some(host) = u.host_str() else { return };
        let wire = match u.scheme() {
            "https" | "wss" => Wire::Tls,
            _ => Wire::Plain,
        };
        let port = u.port_or_known_default().unwrap_or(443);
        self.add(from, host, port, wire, used_by);
    }

    fn host(&mut self, from: Origin, host: &str, used_by: &str) {
        self.add(from, host, 443, Wire::Tls, used_by);
    }
}

/// Whether `pattern` of `deployment.private_hosts` names `host` (`*.corp.example.com`: the names
/// under it).
fn names(pattern: &str, host: &str) -> bool {
    let p = pattern.trim().to_ascii_lowercase();
    match p.strip_prefix("*.") {
        Some(domain) => host.ends_with(&format!(".{domain}")),
        None => p == host,
    }
}

fn set(home: &Path, env: &str) -> bool {
    !env.is_empty() && neo_store::config::read_secret(home, env).is_some()
}

/// The list for `config`. A feature that is off adds nothing.
pub fn needs(config: &Config, home: &Path) -> Vec<Need> {
    use Origin::{Mcp, Server, Tools};
    let mut n = Needs::default();

    for (name, p) in config.effective_providers() {
        if is_engine_kind(&p.kind)
            || !config
                .effective_models()
                .values()
                .any(|m| m.provider == name)
        {
            continue;
        }
        let what = format!("model provider {name}");
        n.url(Server, &p.base_url, &what);
        if let Some(o) = &p.oauth {
            let what = format!("{what}: its token");
            match o.grant.as_str() {
                "google_metadata" if o.token_url.is_empty() => {
                    n.add(Server, "metadata.google.internal", 80, Wire::Plain, &what);
                }
                "jwt_bearer" if o.token_url.is_empty() => {
                    n.host(Server, "oauth2.googleapis.com", &what);
                }
                _ => n.url(Server, &o.token_url, &what),
            }
        }
    }
    // Only when somebody asks for it in Settings › Models.
    n.host(Server, "models.dev", "model list download, on demand");

    let web = &config.web.search;
    let mut engines = vec![web.provider.clone()];
    engines.extend(web.fallbacks.iter().cloned());
    for (i, engine) in engines.iter().enumerate() {
        let (url, key) = match engine.as_str() {
            "tavily" => ("https://api.tavily.com", web.api_key_env.as_str()),
            "brave" => ("https://api.search.brave.com", "BRAVE_SEARCH_API_KEY"),
            "exa" => ("https://api.exa.ai", "EXA_API_KEY"),
            "ddg" => ("https://html.duckduckgo.com", ""),
            "searxng" => (web.searxng.url.as_str(), ""),
            _ => continue,
        };
        let key = web.key_env.get(engine).map_or(key, String::as_str);
        // Without its key an engine is passed over; the default one is then not in use.
        if !key.is_empty() && !set(home, key) {
            continue;
        }
        let what = if i == 0 {
            "web search"
        } else {
            "web search (fallback)"
        };
        n.url(Server, url, what);
    }
    if set(home, &config.web.x_search.api_key_env) {
        n.host(Server, "api.x.ai", "X search");
    }

    let chat = &config.chat;
    if chat.slack.enabled {
        for h in ["slack.com", "wss-primary.slack.com", "files.slack.com"] {
            n.host(Server, h, "Slack");
        }
    }
    if chat.teams.enabled {
        for h in [
            "login.microsoftonline.com",
            "login.botframework.com",
            "smba.trafficmanager.net",
        ] {
            n.host(Server, h, "Microsoft Teams");
        }
    }

    if config.update.check {
        n.host(Server, "api.github.com", "update check");
        if config.update.auto_install {
            n.host(Server, "github.com", "updates");
            n.host(Server, "release-assets.githubusercontent.com", "updates");
        }
    }
    // Only once somebody turned notifications on: the key of the server exists then.
    if home.join("plugin-data").join("web-push").is_dir() {
        for h in [
            "fcm.googleapis.com",
            "updates.push.services.mozilla.com",
            "web.push.apple.com",
        ] {
            n.host(Server, h, "browser notifications");
        }
    }
    if set(home, &config.model_ranking.api_key_env) {
        n.host(Server, "artificialanalysis.ai", "model ranking");
    }

    if config.code.enabled {
        let code = &config.code;
        let or = |v: &str, d: &str| {
            if v.is_empty() {
                d.to_owned()
            } else {
                v.to_owned()
            }
        };
        n.url(
            Server,
            &or(&code.api_url, "https://api.github.com"),
            "code mode: GitHub",
        );
        let web = or(&code.web_url, "https://github.com");
        n.url(Server, &web, "code mode: GitHub sign-in");
        n.url(Tools, &web, "code mode: git");
        if set(home, &code.gitlab.token_env) || !code.gitlab.client_id.is_empty() {
            let gitlab = or(&code.gitlab.web_url, "https://gitlab.com");
            n.url(Server, &gitlab, "code mode: GitLab");
            n.url(Tools, &gitlab, "code mode: git");
        }
    }

    if config.skills.hub.enabled {
        n.host(Server, "api.github.com", "skills hub");
        n.host(Server, "raw.githubusercontent.com", "skills hub");
        for s in &config.skills.hub.sources {
            n.url(Server, &s.url, &format!("skills hub: {}", s.id));
        }
    }

    let full = &config.backup.full;
    if full.enabled {
        if let Some((scheme, rest)) = full.to.as_deref().and_then(|t| t.split_once("://")) {
            let first = rest.split('/').next().unwrap_or_default();
            let what = "full backup";
            match (&full.endpoint, scheme) {
                (Some(url), _) => n.url(Server, url, what),
                (None, "s3") => n.host(Server, &format!("s3.{}.amazonaws.com", full.region), what),
                (None, "gs") => n.host(Server, "storage.googleapis.com", what),
                (None, "azure") => n.host(Server, &format!("{first}.blob.core.windows.net"), what),
                _ => {}
            }
            if scheme == "gs" {
                n.add(Server, "metadata.google.internal", 80, Wire::Plain, what);
            }
            if scheme == "azure" && !set(home, "AZURE_STORAGE_SAS_TOKEN") {
                n.host(Server, "login.microsoftonline.com", what);
            }
        }
    }

    if config.tools.enabled {
        let r = &config.registries;
        for (url, what) in [
            (&r.npm, "npm registry"),
            (&r.pypi, "PyPI index"),
            (&r.go, "Go proxy"),
        ] {
            if let Some(url) = url {
                n.url(Tools, url, what);
                if config.mcp.enabled && config.mcp.allow_launchers && what != "Go proxy" {
                    n.url(Mcp, url, what);
                }
            }
        }
        for s in config.tools.network.internal_services() {
            n.add(
                Tools,
                &s.host,
                s.port,
                Wire::Plain,
                "tools.network.internal",
            );
        }
        for entry in &config.tools.network.allow {
            if let Some((host, port)) = entry.rsplit_once(':') {
                if let Ok(port) = port.parse() {
                    if !host.contains('*') {
                        n.add(Tools, host, port, Wire::Plain, "tools.network.allow");
                    }
                }
            }
        }
    }

    if config.mcp.enabled {
        n.host(
            Server,
            "registry.modelcontextprotocol.io",
            "MCP catalog, on demand",
        );
        for (name, s) in &config.mcp_servers {
            if !s.enabled {
                continue;
            }
            let what = format!("MCP server {name}");
            if let Some(url) = &s.url {
                n.url(Server, url, &what);
            }
            if let Some(o) = &s.oauth {
                if let Some(url) = &o.token_url {
                    n.url(Server, url, &format!("{what}: its token"));
                }
            }
            // A launcher downloads its server from a registry, unless one of the company is set.
            let launcher = s.command.as_deref().and_then(|c| c.rsplit('/').next());
            match launcher {
                Some("npx") if config.registries.npm.is_none() => {
                    n.host(Mcp, "registry.npmjs.org", &what);
                }
                Some("uvx") if config.registries.pypi.is_none() => {
                    n.host(Mcp, "pypi.org", &what);
                    n.host(Mcp, "files.pythonhosted.org", &what);
                }
                _ => {}
            }
        }
        if config.mcp.osv_check && config.mcp.allow_launchers {
            n.host(Server, "api.osv.dev", "package check before an MCP start");
        }
    }

    if let Ok(Some(url)) = config.database.postgres_url(home) {
        if let Ok(u) = url::Url::parse(&url) {
            if let Some(host) = u.host_str() {
                let plain = u
                    .query_pairs()
                    .any(|(k, v)| k == "sslmode" && v == "disable");
                let wire = if plain { Wire::Plain } else { Wire::Postgres };
                n.add(Server, host, u.port().unwrap_or(5432), wire, "database");
            }
            match u.query_pairs().find(|(k, _)| k == "neo_identity") {
                Some((_, v)) if v == "azure" => {
                    n.host(Server, "login.microsoftonline.com", "database identity");
                }
                Some((_, v)) if v == "google" => n.add(
                    Server,
                    "metadata.google.internal",
                    80,
                    Wire::Plain,
                    "database identity",
                ),
                _ => {}
            }
        }
    }

    let private = &config.deployment.private_hosts;
    let services = config.tools.network.internal_services();
    n.0.into_iter()
        .map(|((from, host, port), (wire, uses))| Need {
            must_private: private.iter().any(|p| names(p, &host)),
            internal: services
                .iter()
                .find(|s| from == Origin::Tools && s.host == host && s.port == port)
                .cloned(),
            from,
            host,
            port,
            wire,
            uses,
        })
        .collect()
}

/// The list as a table, for a network team.
pub fn table(needs: &[Need]) -> String {
    let width = needs
        .iter()
        .map(|n| n.host.len() + 1 + n.port.to_string().len())
        .max()
        .unwrap_or(0)
        .max("HOST:PORT".len());
    let mut out = format!(
        "{:<6} {:<width$} {:<8} USED FOR\n",
        "FROM", "HOST:PORT", "PRIVATE"
    );
    for n in needs {
        out.push_str(&format!(
            "{:<6} {:<width$} {:<8} {}\n",
            n.from.name(),
            format!("{}:{}", n.host, n.port),
            if n.must_private { "required" } else { "-" },
            n.uses.join(", "),
        ));
    }
    out
}

/// One need and what the check found.
#[derive(Debug, Clone, Serialize)]
pub struct Checked {
    #[serde(flatten)]
    pub need: Need,
    /// `None`: the part that connects cannot be asked.
    pub probe: Option<Probe>,
    /// `ok`, `warn`, `fail`.
    pub level: &'static str,
    pub text: String,
}

/// What to say of a probe, and what to do about a failure.
fn judge(need: &Need, probe: Option<&Probe>) -> (&'static str, String) {
    let at = format!(
        "{}:{} ({}, from {})",
        need.host,
        need.port,
        need.uses.join(", "),
        need.from.name()
    );
    let Some(p) = probe else {
        return (
            "warn",
            format!(
                "{at}: not checked, the {} daemon does not answer",
                need.from.name()
            ),
        );
    };
    let reach = match p.private {
        Some(true) => "private address",
        Some(false) => "public address",
        None => "address resolved by the proxy",
    };
    let via = p
        .proxy
        .as_deref()
        .map(|x| format!(", through the proxy {x}"))
        .unwrap_or_default();
    let detail = &p.detail;
    if let Some(s) = &need.internal {
        let outside = p
            .addresses
            .iter()
            .any(|a| a.parse().map_or(true, |ip| !s.permits(ip)));
        if outside {
            return (
                "fail",
                format!(
                    "{at}: resolves to {}, outside the declared range {}/{}: the proxy refuses it",
                    p.addresses.join(", "),
                    s.net,
                    s.prefix
                ),
            );
        }
        if p.step == Step::Connect {
            return (
                "fail",
                format!(
                    "{at}: no connection to {} ({detail}): the firewall of the tool daemon \
                     (install.sh --tools-network-internal, IPAddressAllow=) or of the network refuses it",
                    p.addresses.join(", ")
                ),
            );
        }
    }
    match p.step {
        Step::Done if need.must_private && p.private == Some(false) => (
            "fail",
            format!(
                "{at}: must be private but resolves to {}: check the private DNS zone",
                p.addresses.join(", ")
            ),
        ),
        Step::Done => ("ok", format!("{at}: reached, {reach}{via}")),
        Step::Name => (
            "fail",
            format!("{at}: the name does not resolve ({detail}): check the DNS zone"),
        ),
        Step::Connect => (
            "fail",
            format!(
                "{at}: no connection to {} ({detail}): open the port in the firewall",
                p.addresses.join(", ")
            ),
        ),
        Step::Proxy => (
            "fail",
            format!("{at}: the proxy fails{via} ({detail}): allow the host on the proxy"),
        ),
        Step::Certificate => (
            "fail",
            format!(
                "{at}: TLS fails{via} ({detail}): add the company's certificate authority to the \
                 system, or stop the inspection for this host"
            ),
        ),
    }
}

async fn ask(
    need: &Need,
    tools: Option<&ToolClient>,
    mcp: Option<&McpDaemonClient>,
) -> Option<Probe> {
    match need.from {
        Origin::Server => {
            // With `deployment.proxy`, the check goes the way the clients go.
            let env = |name: &str| match neo_core::outbound::declared() {
                Some(p) if name.eq_ignore_ascii_case("https_proxy") => {
                    (!p.is_direct(&need.host)).then(|| p.address_with_credentials())
                }
                Some(_) if name.to_ascii_lowercase().ends_with("_proxy") => None,
                _ => std::env::var(name).ok(),
            };
            Some(neo_tools::netprobe::probe(&need.host, need.port, need.wire, PATIENCE, &env).await)
        }
        Origin::Tools => {
            let (tx, _rx) = tokio::sync::mpsc::channel(1);
            let never = tokio_util::sync::CancellationToken::new();
            let id = format!("net-{}-{}", need.host.replace(['.', ':'], "-"), need.port);
            let out = tools?
                .exec_with_cancel(
                    "doctor",
                    &id.chars().take(64).collect::<String>(),
                    CHECK,
                    serde_json::json!({"host": need.host, "port": need.port, "wire": need.wire}),
                    neo_tools::wire::Limits {
                        timeout_s: 30,
                        max_output: 4096,
                    },
                    tx,
                    &never,
                )
                .await
                .ok()?;
            serde_json::from_str(&out.content).ok()
        }
        Origin::Mcp => mcp?.probe(&need.host, need.port, need.wire).await,
    }
}

/// The check of the running server, as the checks of the diagnostic.
pub async fn run(app: &crate::app::AppState) -> Vec<crate::doctor::Check> {
    let needs = needs(&app.models.config(), &app.secrets.home);
    let mcp = app.mcp_service();
    let mcp = mcp.as_ref().and_then(|m| m.daemon()).map(|d| d.as_ref());
    check(needs, app.sessions.tools.as_deref(), mcp)
        .await
        .into_iter()
        .map(|c| crate::doctor::check("network", c.level, c.text))
        .collect()
}

/// Checks every need, from where it connects, a few at a time; each step has a few seconds.
pub async fn check(
    needs: Vec<Need>,
    tools: Option<&ToolClient>,
    mcp: Option<&McpDaemonClient>,
) -> Vec<Checked> {
    futures::stream::iter(needs)
        .map(|need| async move {
            let probe = ask(&need, tools, mcp).await;
            let (level, text) = judge(&need, probe.as_ref());
            Checked {
                need,
                probe,
                level,
                text,
            }
        })
        .buffered(16)
        .collect()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts(config: &Config) -> Vec<String> {
        let home = tempfile::tempdir().unwrap();
        needs(config, home.path())
            .into_iter()
            .map(|n| n.host)
            .collect()
    }

    #[test]
    fn a_feature_that_is_off_adds_no_host() {
        let home = tempfile::tempdir().unwrap();
        let mut c = Config::default_for(home.path());
        c.update.check = false;
        c.code.enabled = false;
        c.skills.hub.enabled = false;
        c.mcp.enabled = false;
        let off = hosts(&c);
        for h in [
            "slack.com",
            "smba.trafficmanager.net",
            "api.github.com",
            "api.osv.dev",
            "registry.npmjs.org",
        ] {
            assert!(!off.iter().any(|x| x == h), "{h} in {off:?}");
        }
        c.chat.teams.enabled = true;
        c.deployment.private_hosts = vec!["*.trafficmanager.net".into()];
        let list = needs(&c, home.path());
        let teams = list
            .iter()
            .find(|n| n.host == "smba.trafficmanager.net")
            .expect("teams");
        assert!(teams.must_private);
        assert_eq!(teams.uses, ["Microsoft Teams"]);
        assert!(table(&list).contains("required"));
    }

    #[test]
    fn a_public_address_of_a_private_host_is_a_failure() {
        let need = Need {
            from: Origin::Server,
            host: "db.corp.example.com".into(),
            port: 5432,
            wire: Wire::Postgres,
            uses: vec!["database".into()],
            must_private: true,
            internal: None,
        };
        let mut probe = Probe {
            step: Step::Done,
            addresses: vec!["20.1.2.3".into()],
            private: Some(false),
            proxy: None,
            detail: String::new(),
        };
        let (level, text) = judge(&need, Some(&probe));
        assert_eq!(level, "fail");
        assert!(text.contains("private DNS zone"), "{text}");
        probe.private = Some(true);
        assert_eq!(judge(&need, Some(&probe)).0, "ok");
        assert_eq!(judge(&need, None).0, "warn");
    }

    /// Hosts written in the code that neo does not connect to by itself: links shown to a person,
    /// identifiers, examples, and the suggestions of the MCP catalog (listed once configured).
    const NOT_CONNECTED: &[&str] = &[
        // Identifiers and scopes inside a token, never connected to.
        "api.botframework.com",
        "storage.azure.com",
        "ossrdbms-aad.database.windows.net",
        "www.googleapis.com",
        // The suggestions of the terminal's first run; once chosen, the provider is listed.
        "api.groq.com",
        "api.openai.com",
        // The default provider's address, listed from the configuration.
        "openrouter.ai",
        // The MCP catalog: addresses and documentation pages, listed once a server is configured.
        "api.githubcopilot.com",
        "calendarmcp.googleapis.com",
        "context7.com",
        "developer.paypal.com",
        "developers.asana.com",
        "developers.cloudflare.com",
        "developers.google.com",
        "developers.intercom.com",
        "developers.notion.com",
        "docs.mcp.cloudflare.com",
        "docs.mermaidchart.com",
        "docs.sentry.io",
        "docs.slack.dev",
        "docs.stripe.com",
        "drivemcp.googleapis.com",
        "gmailmcp.googleapis.com",
        "help.figma.com",
        "huggingface.co",
        "linear.app",
        "mcp.asana.com",
        "mcp.atlassian.com",
        "mcp.context7.com",
        "mcp.draw.io",
        "mcp.excalidraw.com",
        "mcp.figma.com",
        "mcp.intercom.com",
        "mcp.linear.app",
        "mcp.mermaid.ai",
        "mcp.notion.com",
        "mcp.paypal.com",
        "mcp.render.com",
        "mcp.sentry.dev",
        "mcp.slack.com",
        "mcp.stripe.com",
        "mcp.supabase.com",
        "render.com",
        "supabase.com",
        "www.atlassian.com",
    ];

    /// The hosts of the `https://` and `wss://` literals of `file`, outside comments and tests.
    fn written(file: &Path, out: &mut BTreeMap<String, String>) {
        let text = std::fs::read_to_string(file).unwrap();
        for line in text.lines() {
            if line.trim_start().starts_with("#[cfg(test)]") {
                break;
            }
            if line.trim_start().starts_with("//") {
                continue;
            }
            for scheme in ["\"https://", "\"wss://"] {
                for rest in line.split(scheme).skip(1) {
                    let host: String = rest
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
                        .collect();
                    let example = ["example", ".test", ".invalid", ".local"]
                        .iter()
                        .any(|e| host.contains(e));
                    if host.contains('.') && !example {
                        out.insert(host, file.display().to_string());
                    }
                }
            }
        }
    }

    fn walk(dir: &Path, out: &mut BTreeMap<String, String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                if !path.ends_with("tests") {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|x| x == "rs")
                && !path.ends_with("netcheck.rs")
                && !path.ends_with("tests.rs")
            {
                written(&path, out);
            }
        }
    }

    #[test]
    fn a_new_host_in_the_code_is_in_the_list_or_says_why_not() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut found = BTreeMap::new();
        for c in ["cli", "core", "extensions", "server", "store", "tools"] {
            walk(&crates.join(c).join("src"), &mut found);
        }
        let here = include_str!("netcheck.rs");
        let listed = here.split("#[cfg(test)]").next().unwrap();
        let missing: Vec<String> = found
            .iter()
            .filter(|(h, _)| !listed.contains(h.as_str()) && !NOT_CONNECTED.contains(&h.as_str()))
            .map(|(h, f)| format!("{h} ({f})"))
            .collect();
        assert!(
            missing.is_empty(),
            "add them to netcheck::needs, or to NOT_CONNECTED:\n{}",
            missing.join("\n")
        );
    }
}
