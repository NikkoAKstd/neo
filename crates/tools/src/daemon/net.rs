//! Politique réseau du démon : son PLAFOND, la politique effective d'un appel, et ce que
//! le lanceur en fait ([`NetPlan`]).
//!
//! Le serveur envoie, avec chaque `shell_exec` / `execute_code`, sa politique (`tools.network` de
//! config.yaml). Le démon a la sienne (`--network-file`, `/etc/neo/tools-network`, fichier
//! du propriétaire root) : un PLAFOND que rien de ce que dit le serveur n'assouplit. La politique
//! effective est la plus stricte des deux ([`neo_core::netpolicy::NetSettings::meet`]). Un
//! plafond absent est `open` : le comportement historique (les règles IP de l'unité s'appliquent
//! toujours). Un plafond illisible ou invalide est `deny` (échec fermé).
//!
//! Format du fichier (une directive par ligne, `#` commente) :
//! ```text
//! mode allowlist
//! allow @registries
//! allow github.com
//! ```

use std::path::Path;

use neo_core::netpolicy::{HostRule, InternalService, NetMode, NetSettings};

/// Plus grand fichier de politique réseau, en octets.
pub const NETWORK_FILE_MAX: usize = 16 * 1024;
/// Où l'unité le met par défaut.
pub const DEFAULT_NETWORK_FILE: &str = "/etc/neo/tools-network";

/// Ce qu'un appel fait de son réseau, une fois la politique effective calculée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetPlan {
    /// Le réseau du démon (mode `open`).
    Open,
    /// Espace de noms réseau vide.
    Deny,
    /// Espace de noms réseau vide + proxy filtrant limité à ces hôtes.
    Allow(Vec<HostRule>, Vec<InternalService>),
}

/// Politique effective d'un appel : le plafond du démon, resserré par la demande du serveur. Une
/// demande invalide est traitée comme `deny`.
pub fn effective(ceiling: &NetSettings, requested: Option<&NetSettings>) -> NetSettings {
    let mut eff = match requested {
        None => return ceiling.clone(),
        Some(r) if r.validate().is_err() => ceiling.meet(&NetSettings {
            mode: NetMode::Deny,
            allow: Vec::new(),
            ..Default::default()
        }),
        Some(r) => ceiling.meet(r),
    };
    // Un service interne demande les DEUX déclarations : celle du démon et celle du serveur.
    let declared = ceiling.internal_services();
    eff.internal = eff
        .internal_services()
        .iter()
        .filter(|s| declared.contains(s))
        .map(InternalService::render)
        .collect();
    if eff.mode == NetMode::Allowlist && eff.allow.is_empty() && eff.internal.is_empty() {
        eff.mode = NetMode::Deny;
    }
    eff
}

pub fn plan(eff: &NetSettings) -> NetPlan {
    match eff.mode {
        NetMode::Open => NetPlan::Open,
        NetMode::Deny => NetPlan::Deny,
        NetMode::Allowlist => {
            let (rules, internal) = (eff.rules(), eff.internal_services());
            if rules.is_empty() && internal.is_empty() {
                NetPlan::Deny
            } else {
                NetPlan::Allow(rules, internal)
            }
        }
    }
}

/// Variables d'environnement qui orientent les clients usuels (pip, npm, cargo, curl, git...) vers
/// le proxy. Le vrai verrou est l'espace de noms réseau, pas ces variables.
#[cfg(target_os = "linux")]
pub fn proxy_env() -> Vec<(&'static str, &'static str)> {
    use super::netproxy::PROXY_URL;
    vec![
        ("HTTP_PROXY", PROXY_URL),
        ("HTTPS_PROXY", PROXY_URL),
        ("ALL_PROXY", PROXY_URL),
        ("http_proxy", PROXY_URL),
        ("https_proxy", PROXY_URL),
        ("all_proxy", PROXY_URL),
        ("NO_PROXY", ""),
        ("no_proxy", ""),
    ]
}

/// Lit une politique au format du fichier.
pub fn parse_network_text(text: &str) -> Result<NetSettings, String> {
    let mut s = NetSettings::default();
    let mut mode_seen = false;
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let n = i + 1;
        let (key, val) = line
            .split_once(char::is_whitespace)
            .map(|(k, v)| (k, v.trim()))
            .unwrap_or((line, ""));
        match key {
            "mode" => {
                if mode_seen {
                    return Err(format!("line {n}: `mode` given twice"));
                }
                mode_seen = true;
                s.mode = match val {
                    "deny" => NetMode::Deny,
                    "allowlist" => NetMode::Allowlist,
                    "open" => NetMode::Open,
                    _ => return Err(format!("line {n}: mode must be deny, allowlist or open")),
                };
            }
            "allow" => s.allow.push(val.to_string()),
            "internal" => s.internal.push(val.to_string()),
            // The company's proxy, read by [`parse_outbound`].
            "proxy" | "proxy-auth-env" | "no-proxy" => {}
            _ => return Err(format!("line {n}: unknown directive")),
        }
    }
    s.validate()?;
    Ok(s)
}

/// The company's proxy declared in the same file (`proxy`, `proxy-auth-env`, `no-proxy`).
pub fn parse_outbound(
    text: &str,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<crate::outbound::Outbound>, String> {
    let (mut url, mut auth, mut direct) = (None, None, Vec::new());
    for line in text.lines().map(str::trim) {
        match line.split_once(char::is_whitespace) {
            Some(("proxy", v)) => url = Some(v.trim()),
            Some(("proxy-auth-env", v)) => auth = Some(v.trim()),
            Some(("no-proxy", v)) => direct.push(v.trim().to_string()),
            _ => {}
        }
    }
    let Some(url) = url else { return Ok(None) };
    let credentials = match auth {
        Some(name) => Some(env(name).ok_or_else(|| format!("the variable {name} is not set"))?),
        None => None,
    };
    crate::outbound::Outbound::new(url, credentials, &direct).map(Some)
}

/// Le plafond du démon : le fichier (absent = rien) puis les arguments `--network-mode` et
/// `--network-allow` (mêmes directives). Le fichier doit appartenir à `trusted_uid` et n'être
/// inscriptible ni par le groupe ni par les autres (sinon le plafond serait modifiable par
/// quelqu'un d'autre que l'administrateur).
pub fn load_network(
    file: Option<&Path>,
    args: &[String],
    trusted_uid: u32,
) -> Result<NetSettings, String> {
    let mut text = read_network_file(file, trusted_uid)?;
    for a in args {
        text.push('\n');
        text.push_str(a);
    }
    parse_network_text(&text)
}

/// The file of the daemon, refused when another than root could have written it. Absent: empty.
#[cfg(unix)]
fn read_network_file(file: Option<&Path>, trusted_uid: u32) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;
    let mut text = String::new();
    if let Some(path) = file {
        match std::fs::symlink_metadata(path) {
            Ok(m) => {
                if !m.file_type().is_file() {
                    return Err("the network file is not a regular file".into());
                }
                if m.uid() != trusted_uid || m.mode() & 0o022 != 0 {
                    return Err(
                        "the network file must be owned by root and not writable by group or others"
                            .into(),
                    );
                }
                if m.len() > NETWORK_FILE_MAX as u64 {
                    return Err("the network file is too large".into());
                }
                text = std::fs::read_to_string(path)
                    .map_err(|e| format!("cannot read the network file: {}", e.kind()))?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot inspect the network file: {}", e.kind())),
        }
    }
    Ok(text)
}

/// The company's proxy of the daemon's file (see [`parse_outbound`]).
#[cfg(unix)]
pub fn load_outbound(
    file: Option<&Path>,
    args: &[String],
    trusted_uid: u32,
) -> Result<Option<crate::outbound::Outbound>, String> {
    let mut text = read_network_file(file, trusted_uid)?;
    for a in args {
        text.push('\n');
        text.push_str(a);
    }
    parse_outbound(&text, &|name| std::env::var(name).ok())
}
