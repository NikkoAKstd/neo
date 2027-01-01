//! Politique réseau des commandes de l'agent (`tools.network` de config.yaml).
//!
//! Trois modes pour `shell_exec` et `execute_code` :
//! - `open` : comportement historique (sortie Internet ouverte, bornée par les règles IP de l'unité
//!   systemd du démon : loopback, réseaux privés, lien-local et métadonnées cloud refusés) ;
//! - `allowlist` : seuls les hôtes déclarés (`hôte` ou `hôte:port`, port 443 par défaut) sont
//!   joignables, par le proxy filtrant du démon ;
//! - `deny` : aucun accès réseau.
//!
//! Ce module ne fait QUE de la logique pure (syntaxe, validation, composition) : l'imposition est
//! dans le démon d'outils (espace de noms réseau par appel, proxy filtrant). Le démon a aussi sa
//! propre politique (un PLAFOND, `/etc/neo/tools-network`) ; la politique effective d'un
//! appel est la plus stricte des deux ([`NetSettings::meet`]) : un serveur compromis, ou un modèle
//! qui forgerait l'argument, ne peut jamais ouvrir ce que le démon ferme.
//!
//! Règles d'hôte volontairement étroites : noms DNS exacts (pas de joker, pas d'IP, pas de nom
//! réservé), pour qu'une entrée ne puisse pas viser le réseau interne par la syntaxe.

use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv6Addr};

/// Entrées de `tools.network.allow` au plus.
pub const MAX_ALLOW_ENTRIES: usize = 64;
/// Port par défaut d'une entrée sans port.
pub const DEFAULT_PORT: u16 = 443;

/// Registres de paquets connus (préréglages `@pypi`, `@npm`, `@crates`, `@registries`). `github.com`
/// n'en fait PAS partie : c'est une source de code arbitraire (dépendances git), à déclarer
/// explicitement.
pub const PYPI_HOSTS: [&str; 2] = ["pypi.org", "files.pythonhosted.org"];
pub const NPM_HOSTS: [&str; 1] = ["registry.npmjs.org"];
pub const CRATES_HOSTS: [&str; 3] = ["crates.io", "index.crates.io", "static.crates.io"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NetMode {
    /// Aucun accès réseau.
    Deny,
    /// Seulement les hôtes déclarés.
    Allowlist,
    /// Sortie ouverte (défaut : comportement historique).
    #[default]
    Open,
}

impl NetMode {
    pub fn as_str(self) -> &'static str {
        match self {
            NetMode::Deny => "deny",
            NetMode::Allowlist => "allowlist",
            NetMode::Open => "open",
        }
    }
}

/// Un hôte joignable : nom DNS exact et port.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostRule {
    pub host: String,
    pub port: u16,
}

impl HostRule {
    pub fn render(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

/// `tools.network` : le mode et, en `allowlist`, les entrées (`hôte`, `hôte:port` ou préréglage
/// `@pypi` / `@npm` / `@crates` / `@registries`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetSettings {
    pub mode: NetMode,
    pub allow: Vec<String>,
    /// Services du réseau privé (`allowlist` seulement) : `"nom:port CIDR"` ([`InternalService`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub internal: Vec<String>,
}

/// Un service interne déclaré : un nom exact, un port, et la plage privée où il doit se résoudre. Les plages sont
/// bornées aux réseaux privés (RFC 1918, IPv6 ULA) : le loopback, le lien-local (métadonnées cloud), le CGNAT
/// (tailnet) n'y entrent jamais.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalService {
    pub host: String,
    pub port: u16,
    pub net: IpAddr,
    pub prefix: u8,
}

/// Entrées de `tools.network.internal` au plus.
pub const MAX_INTERNAL_ENTRIES: usize = 32;

const AWS_METADATA_V6: Ipv6Addr = Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254);
const TAILNET_V6: Ipv6Addr = Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 0);

fn in_range(ip: IpAddr, net: IpAddr, prefix: u8) -> bool {
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(n)) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
            u32::from(a) & mask == u32::from(n) & mask
        }
        (IpAddr::V6(a), IpAddr::V6(n)) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(prefix)).unwrap_or(0);
            u128::from(a) & mask == u128::from(n) & mask
        }
        _ => false,
    }
}

impl InternalService {
    pub fn parse(entry: &str) -> Result<InternalService, String> {
        let bad = |why: &str| Err(format!("{entry:?}: {why}"));
        let mut parts = entry.split(' ');
        let (Some(target), Some(range), None) = (parts.next(), parts.next(), parts.next()) else {
            return bad(
                "write `name:port range`, for instance `git.corp.internal:443 10.20.0.0/24`",
            );
        };
        let Some((host, port)) = target.rsplit_once(':') else {
            return bad("the port is required");
        };
        let Some(port) = port.parse::<u16>().ok().filter(|p| *p > 0) else {
            return bad("the port must be 1..=65535");
        };
        let Some(host) = normalize_host(host) else {
            return bad("not a plain DNS name (no wildcard, no IP address)");
        };
        // Les noms internes sont ici attendus ; jamais la machine elle-même ni les métadonnées.
        if host == "localhost" || host.ends_with(".localhost") || host.starts_with("metadata") {
            return bad("this name cannot be declared");
        }
        let Some((net, prefix)) = range.split_once('/') else {
            return bad("the range is a CIDR, for instance 10.20.0.5/32");
        };
        let (Ok(net), Ok(prefix)) = (net.parse::<IpAddr>(), prefix.parse::<u8>()) else {
            return bad("invalid range");
        };
        let ok = match net {
            IpAddr::V4(a) => (16..=32).contains(&prefix) && a.is_private(),
            IpAddr::V6(a) => {
                (48..=128).contains(&prefix)
                    && a.segments()[0] & 0xfe00 == 0xfc00
                    && !in_range(net, IpAddr::V6(TAILNET_V6), 48)
            }
        };
        if !ok {
            return bad(
                "the range must be inside a private network (10/8, 172.16/12, 192.168/16, fc00::/7), /16 (IPv6: /48) or narrower",
            );
        }
        Ok(InternalService {
            host,
            port,
            net,
            prefix,
        })
    }

    /// L'adresse `ip` peut-elle être celle de ce service ?
    pub fn permits(&self, ip: IpAddr) -> bool {
        in_range(ip, self.net, self.prefix) && ip != IpAddr::V6(AWS_METADATA_V6)
    }

    pub fn render(&self) -> String {
        format!("{}:{} {}/{}", self.host, self.port, self.net, self.prefix)
    }
}

/// Nom d'hôte ramené à sa forme canonique : minuscules ASCII, un point final retiré. `None` si ce
/// n'est pas un nom DNS ordinaire (autre caractère que lettres, chiffres, `-`, `.`; étiquette vide
/// ou trop longue ; étiquette finale numérique ou hexadécimale, qui est une adresse IP écrite d'une
/// forme historique : `2130706433`, `0x7f.1`, `127.1`).
pub fn normalize_host(raw: &str) -> Option<String> {
    let h = raw.strip_suffix('.').unwrap_or(raw).to_ascii_lowercase();
    if h.is_empty() || h.len() > 253 || !h.is_ascii() {
        return None;
    }
    for label in h.split('.') {
        let b = label.as_bytes();
        if b.is_empty()
            || b.len() > 63
            || b[0] == b'-'
            || b[b.len() - 1] == b'-'
            || !b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
        {
            return None;
        }
    }
    let last = h.rsplit('.').next().unwrap_or("");
    if last.bytes().all(|b| b.is_ascii_digit()) || last.starts_with("0x") {
        return None;
    }
    Some(h)
}

/// Noms qui désignent la machine ou son réseau interne, refusés par leur nom quelle que soit la
/// réponse du DNS (plancher de l'upstream : `metadata.google.internal` même sans résolution).
pub fn is_internal_name(host: &str) -> bool {
    let h = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    h == "localhost"
        || h.ends_with(".localhost")
        || h == "metadata.google.internal"
        || h == "metadata.goog"
        || h == "metadata"
        || h.ends_with(".internal")
        || h.ends_with(".local")
        || h.ends_with(".localdomain")
        || h.ends_with(".lan")
        || h.ends_with(".home.arpa")
        || !h.contains('.')
}

/// Une entrée de `allow`, développée en règles.
pub fn parse_entry(entry: &str) -> Result<Vec<HostRule>, String> {
    let e = entry.trim();
    if e.is_empty() || e != entry {
        return Err("empty entry or surrounding whitespace".into());
    }
    if let Some(preset) = e.strip_prefix('@') {
        let hosts: Vec<&str> = match preset {
            "pypi" => PYPI_HOSTS.to_vec(),
            "npm" => NPM_HOSTS.to_vec(),
            "crates" => CRATES_HOSTS.to_vec(),
            "registries" => PYPI_HOSTS
                .iter()
                .chain(NPM_HOSTS.iter())
                .chain(CRATES_HOSTS.iter())
                .copied()
                .collect(),
            _ => {
                return Err(format!(
                    "unknown preset @{preset} (known: @pypi, @npm, @crates, @registries)"
                ))
            }
        };
        return Ok(hosts
            .into_iter()
            .map(|h| HostRule {
                host: h.to_string(),
                port: DEFAULT_PORT,
            })
            .collect());
    }
    if e.contains(['*', '/', '@', '[', ']', '\\', '?', '#', '%', ' ']) {
        return Err(format!(
            "{e:?}: write a plain host name (no wildcard, scheme, path, user, IPv6 literal)"
        ));
    }
    let (host, port) = match e.rsplit_once(':') {
        Some((h, p)) => {
            if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("{e:?}: invalid port"));
            }
            let n: u32 = p.parse().map_err(|_| format!("{e:?}: invalid port"))?;
            if n == 0 || n > 65535 {
                return Err(format!("{e:?}: port must be 1..=65535"));
            }
            (h, n as u16)
        }
        None => (e, DEFAULT_PORT),
    };
    let Some(host) = normalize_host(host) else {
        return Err(format!(
            "{e:?}: not a plain DNS name (IP addresses and numeric forms are refused)"
        ));
    };
    if is_internal_name(&host) {
        return Err(format!("{e:?}: internal or local names are refused"));
    }
    Ok(vec![HostRule { host, port }])
}

impl NetSettings {
    pub fn validate(&self) -> Result<(), String> {
        match self.mode {
            NetMode::Open | NetMode::Deny => {
                if !self.allow.is_empty() || !self.internal.is_empty() {
                    return Err(format!(
                        "`allow` and `internal` only go with mode allowlist (mode is {})",
                        self.mode.as_str()
                    ));
                }
            }
            NetMode::Allowlist => {
                if self.internal.len() > MAX_INTERNAL_ENTRIES {
                    return Err(format!("at most {MAX_INTERNAL_ENTRIES} internal entries"));
                }
                for e in &self.internal {
                    InternalService::parse(e).map_err(|m| format!("internal: {m}"))?;
                }
                if self.allow.is_empty() && self.internal.is_empty() {
                    return Err(
                        "mode allowlist needs at least one `allow` entry (use deny for none)"
                            .into(),
                    );
                }
                if self.allow.len() > MAX_ALLOW_ENTRIES {
                    return Err(format!("at most {MAX_ALLOW_ENTRIES} allow entries"));
                }
                for e in &self.allow {
                    parse_entry(e).map_err(|m| format!("allow: {m}"))?;
                }
            }
        }
        Ok(())
    }

    /// Règles développées, triées, sans doublon. Une entrée invalide est ignorée (échec fermé :
    /// moins d'hôtes, jamais plus).
    pub fn rules(&self) -> Vec<HostRule> {
        let mut v: Vec<HostRule> = self
            .allow
            .iter()
            .filter_map(|e| parse_entry(e).ok())
            .flatten()
            .collect();
        v.sort();
        v.dedup();
        v
    }

    /// Les services internes valides (une entrée invalide est ignorée : moins, jamais plus).
    pub fn internal_services(&self) -> Vec<InternalService> {
        self.internal
            .iter()
            .filter_map(|e| InternalService::parse(e).ok())
            .collect()
    }

    /// `host:port` est-il déclaré, public ou interne ?
    pub fn reaches(&self, host: &str, port: u16) -> bool {
        rules_allow(&self.rules(), host, port)
            || self
                .internal_services()
                .iter()
                .any(|s| s.host == host && s.port == port)
    }

    /// Le plus strict des deux. `deny` l'emporte ; deux `allowlist` donnent l'intersection (vide :
    /// `deny`) ; `allowlist` l'emporte sur `open`.
    pub fn meet(&self, other: &NetSettings) -> NetSettings {
        match (self.mode, other.mode) {
            (NetMode::Deny, _) | (_, NetMode::Deny) => deny(),
            (NetMode::Open, NetMode::Open) => NetSettings::default(),
            (NetMode::Allowlist, NetMode::Open) => {
                canonical(self.rules(), self.internal_services())
            }
            (NetMode::Open, NetMode::Allowlist) => {
                canonical(other.rules(), other.internal_services())
            }
            (NetMode::Allowlist, NetMode::Allowlist) => {
                let theirs = other.rules();
                let both: Vec<HostRule> = self
                    .rules()
                    .into_iter()
                    .filter(|r| theirs.contains(r))
                    .collect();
                let theirs = other.internal_services();
                let inside: Vec<InternalService> = self
                    .internal_services()
                    .into_iter()
                    .filter(|s| theirs.contains(s))
                    .collect();
                canonical(both, inside)
            }
        }
    }
}

fn deny() -> NetSettings {
    NetSettings {
        mode: NetMode::Deny,
        ..NetSettings::default()
    }
}

fn canonical(rules: Vec<HostRule>, internal: Vec<InternalService>) -> NetSettings {
    if rules.is_empty() && internal.is_empty() {
        return deny();
    }
    NetSettings {
        mode: NetMode::Allowlist,
        allow: rules.iter().map(HostRule::render).collect(),
        internal: internal.iter().map(InternalService::render).collect(),
    }
}

/// `host:port` est-il dans les règles ? `host` doit être déjà canonique ([`normalize_host`]).
pub fn rules_allow(rules: &[HostRule], host: &str, port: u16) -> bool {
    rules.iter().any(|r| r.host == host && r.port == port)
}

#[cfg(test)]
mod internal_tests {
    use super::*;

    fn list(allow: &[&str], internal: &[&str]) -> NetSettings {
        NetSettings {
            mode: NetMode::Allowlist,
            allow: allow.iter().map(|s| s.to_string()).collect(),
            internal: internal.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn only_private_ranges_and_exact_names_can_be_declared() {
        for ok in [
            "git.corp.internal:443 10.20.0.0/24",
            "nexus:8081 192.168.1.5/32",
            "pypi.corp.example:443 fd12:3456::/48",
        ] {
            InternalService::parse(ok).unwrap();
        }
        for bad in [
            "git.corp.internal 10.20.0.0/24",
            "git.corp.internal:443",
            "*.corp:443 10.0.0.0/24",
            "localhost:443 10.0.0.0/24",
            "metadata.google.internal:80 10.0.0.0/24",
            "a.corp:443 10.0.0.0/8",
            "a.corp:443 127.0.0.1/32",
            "a.corp:443 169.254.169.254/32",
            "a.corp:443 100.64.0.0/24",
            "a.corp:443 8.8.8.0/24",
            "a.corp:443 fd7a:115c:a1e0::/48",
        ] {
            assert!(InternalService::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_address_outside_the_range_or_the_cloud_metadata_is_refused() {
        let s = InternalService::parse("a.corp:443 10.20.0.0/24").unwrap();
        assert!(s.permits("10.20.0.9".parse().unwrap()));
        assert!(!s.permits("10.20.1.9".parse().unwrap()));
        assert!(!s.permits("127.0.0.1".parse().unwrap()));
        let v6 = InternalService::parse("a.corp:443 fd00:ec2::/48").unwrap();
        assert!(!v6.permits("fd00:ec2::254".parse().unwrap()));
    }

    #[test]
    fn a_service_is_reached_only_when_both_lists_declare_it() {
        let a = list(&[], &["a.corp:443 10.0.0.0/24", "b.corp:443 10.0.0.0/24"]);
        let b = list(&[], &["a.corp:443 10.0.0.0/24"]);
        assert_eq!(a.meet(&b).internal, ["a.corp:443 10.0.0.0/24"]);
        assert!(a.meet(&b).reaches("a.corp", 443));
        assert!(!a.meet(&b).reaches("a.corp", 22));
        assert_eq!(a.meet(&list(&["pypi.org"], &[])).mode, NetMode::Deny);
        a.validate().unwrap();
        let open = NetSettings {
            internal: a.internal.clone(),
            ..NetSettings::default()
        };
        assert!(open.validate().is_err());
    }
}
