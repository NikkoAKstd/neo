//! Politique de sites : des domaines refusés (`deny`, sous-domaines compris)
//! et, si la liste `allow` n'est pas vide, SEULEMENT ces domaines (sous-domaines compris).
//!
//! Reprise d'upstream `website_policy`, `url_safety`, `browser_url_policy` : noms normalisés (casse,
//! point final, IDN en punycode), correspondance sur des FRONTIÈRES de composants (`example.com` ne
//! couvre pas `badexample.com` ni `example.com.evil.org`), aucune IP littérale dans une liste.
//!
//! La politique est jugée sur le NOM de l'hôte, AVANT toute résolution DNS, et de nouveau à chaque
//! redirection par l'appelant. Elle s'ajoute au filtre SSRF (adresses privées, ports) sans le
//! remplacer. Listes vides : aucun effet. Une adresse IP littérale n'est jamais « dans » une liste
//! `allow` (refusée dès qu'une liste `allow` existe) ; avec `deny` seul, elle passe cette politique
//! (le filtre SSRF juge l'adresse).
//!
//! Écart assumé : le nom est jugé, pas l'adresse obtenue : un domaine refusé qui résout vers la même
//! adresse qu'un domaine permis n'est pas reconnu.

use std::net::IpAddr;

/// Nombre maximal d'entrées par liste.
pub const MAX_ENTRIES: usize = 256;

/// Nom d'hôte normalisé : minuscules, sans point final, IDN en punycode ; `Err` si ce n'est pas un nom
/// de domaine (adresse IP, vide, caractère interdit).
pub fn normalize_host(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    // A bracketed or plain IP literal is not a name.
    let bare = t.trim_start_matches('[').trim_end_matches(']');
    if bare.parse::<IpAddr>().is_ok() {
        return Err("an IP address is not a domain name".into());
    }
    let t = t.trim_end_matches('.');
    if t.is_empty() || t.len() > 253 {
        return Err("empty or too long".into());
    }
    if t.contains(['/', ':', '@', '?', '#', ' ', '\\', '\0', '%', '*']) {
        return Err("a domain name only (no scheme, port, path or wildcard)".into());
    }
    let ascii = idna::domain_to_ascii(t).map_err(|_| "not a valid domain name".to_string())?;
    let ascii = ascii.trim_end_matches('.').to_ascii_lowercase();
    if ascii.is_empty() || ascii.starts_with('.') || ascii.contains("..") {
        return Err("not a valid domain name".into());
    }
    // A purely numeric last label is how legacy IPv4 forms (`0x7f.1`, `2130706433`) hide.
    if let Some(last) = ascii.rsplit('.').next() {
        if last.bytes().all(|b| b.is_ascii_digit()) || last.starts_with("0x") {
            return Err("an IP address is not a domain name".into());
        }
    }
    Ok(ascii)
}

/// Une entrée de liste : `example.com` ou `*.example.com` (même sens : le domaine et ses sous-domaines).
fn normalize_entry(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    let t = t.strip_prefix("*.").unwrap_or(t);
    normalize_host(t)
}

/// Pourquoi un site est refusé (texte fixe : jamais le nom lui-même, il vient peut-être du modèle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteRefusal {
    Denied,
    NotAllowed,
    /// L'hôte n'est pas un nom de domaine utilisable avec une liste `allow` (adresse IP, vide).
    NotADomain,
}

impl std::fmt::Display for SiteRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SiteRefusal::Denied => {
                "refused: this site is blocked by the site policy (web.policy.deny)"
            }
            SiteRefusal::NotAllowed => {
                "refused: this site is not in the site policy's allowed list (web.policy.allow)"
            }
            SiteRefusal::NotADomain => "refused: the site policy accepts domain names only",
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SitePolicy {
    deny: Vec<String>,
    allow: Vec<String>,
}

fn covers(entry: &str, host: &str) -> bool {
    host == entry
        || (host.len() > entry.len()
            && host.ends_with(entry)
            && host.as_bytes()[host.len() - entry.len() - 1] == b'.')
}

impl SitePolicy {
    /// Valide et normalise les deux listes ; `Err` nomme la liste et le rang, jamais plus.
    pub fn new(deny: &[String], allow: &[String]) -> Result<SitePolicy, String> {
        let build = |list: &[String], what: &str| -> Result<Vec<String>, String> {
            if list.len() > MAX_ENTRIES {
                return Err(format!("web.policy.{what}: at most {MAX_ENTRIES} entries"));
            }
            let mut out = Vec::new();
            for (i, e) in list.iter().enumerate() {
                let n = normalize_entry(e).map_err(|m| format!("web.policy.{what}[{i}]: {m}"))?;
                if !out.contains(&n) {
                    out.push(n);
                }
            }
            Ok(out)
        };
        Ok(SitePolicy {
            deny: build(deny, "deny")?,
            allow: build(allow, "allow")?,
        })
    }

    /// Aucune règle : tout passe (comportement historique).
    pub fn is_empty(&self) -> bool {
        self.deny.is_empty() && self.allow.is_empty()
    }

    /// Une personne a-t-elle dit quels sites sont permis (`allow`) ?
    pub fn has_allow_list(&self) -> bool {
        !self.allow.is_empty()
    }

    /// Juge un nom d'hôte tel qu'il apparaît dans une URL (casse, point final, IDN normalisés ici).
    pub fn check_host(&self, host: &str) -> Result<(), SiteRefusal> {
        if self.is_empty() {
            return Ok(());
        }
        let name = match normalize_host(host) {
            Ok(n) => n,
            // An IP literal or junk: no domain rule can apply. Only a deny-only policy lets it
            // through (the SSRF filter judges the address).
            Err(_) => {
                return if self.allow.is_empty() {
                    Ok(())
                } else {
                    Err(SiteRefusal::NotADomain)
                };
            }
        };
        if self.deny.iter().any(|d| covers(d, &name)) {
            return Err(SiteRefusal::Denied);
        }
        if !self.allow.is_empty() && !self.allow.iter().any(|a| covers(a, &name)) {
            return Err(SiteRefusal::NotAllowed);
        }
        Ok(())
    }

    /// Juge l'hôte d'une URL absolue (`http(s)://...`) écrite comme le modèle l'a écrite. Une URL
    /// qui ne s'analyse pas n'est pas jugée ici (l'appelant la refuse pour sa propre syntaxe).
    pub fn check_url(&self, url: &str) -> Result<(), SiteRefusal> {
        if self.is_empty() {
            return Ok(());
        }
        match host_of_url(url) {
            Some(h) => self.check_host(&h),
            None => Err(SiteRefusal::NotADomain),
        }
    }
}

/// L'hôte d'une URL `scheme://[user@]host[:port]/...`, sans dépendance. FAIL-CLOSED : une autorité
/// ambiguë (barre oblique inverse, espace ou contrôle, `%` : le parseur WHATWG de l'appelant lirait
/// peut-être un AUTRE hôte) ne donne pas d'hôte. L'appelant qui a l'URL analysée par la crate `url`
/// juge `Url::host_str` (la référence) ; ceci sert aux contrôles avant l'analyse.
pub fn host_of_url(url: &str) -> Option<String> {
    let url = url.trim();
    if url.chars().any(|c| c.is_control() || c == ' ') {
        return None;
    }
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains(['\\', '%']) {
        return None;
    }
    // Userinfo: the host is after the LAST `@` (a name before it is not the host).
    let hostport = authority.rsplit('@').next()?;
    let host = if let Some(stripped) = hostport.strip_prefix('[') {
        stripped.split(']').next()?.to_owned()
    } else {
        hostport.split(':').next()?.to_owned()
    };
    (!host.is_empty()).then_some(host)
}
