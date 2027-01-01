//! Proxy filtrant du démon (`tools.network: allowlist`).
//!
//! Les commandes d'un appel tournent dans un espace de noms réseau VIDE ([`super::netns`]) où seul
//! ce proxy est joignable (`127.0.0.53:3128`, dont le socket d'écoute a été créé DANS l'espace de
//! noms de l'appel puis donné au démon). Aucune adresse n'est donc joignable autrement que par lui :
//! ignorer les variables `HTTP_PROXY` ne mène nulle part.
//!
//! Pour chaque demande (`CONNECT hôte:port`, ou `GET http://hôte/chemin`) :
//! 1. l'hôte doit être un nom DNS exact de la liste (`hôte:port`) : jamais une adresse IP écrite
//!    (décimale, hexadécimale, octale, IPv6, `[::1]`, mappée), jamais un nom interne
//!    (`localhost`, `metadata.google.internal`, `*.internal`...) ;
//! 2. le nom est résolu PAR LE DÉMON, et chaque adresse de la réponse doit être publique (même
//!    filtre que `web_fetch`, [`super::web::ssrf`]) : une seule adresse privée, loopback, lien-local
//!    ou de métadonnées refuse la demande entière (protection contre le DNS rebinding : la
//!    vérification est faite APRÈS la résolution, sur les adresses réellement utilisées) ;
//! 3. la connexion est faite vers l'adresse vérifiée (jamais une seconde résolution) ;
//! 4. une redirection suivie par le client repasse par ici : chaque saut est rejugé.
//!
//! Le proxy ne lit ni ne modifie le contenu TLS. En HTTP clair il retire les en-têtes de
//! connexion, impose `Connection: close` et réécrit `Host`. Bornes : entête 16 Kio, 10 s pour le
//! lire, 32 connexions, 10 min par connexion.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use neo_core::netpolicy::{
    is_internal_name, normalize_host, rules_allow, HostRule, InternalService,
};
use neo_core::site_policy::{SitePolicy, SiteRefusal};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::web::ssrf::{check_addr, parse_ip_lenient, SsrfRefusal};

/// Où écoute le proxy, dans l'espace de noms de chaque appel. 127.0.0.53 est l'adresse de loopback
/// que l'unité accorde déjà (`IPAddressAllow=127.0.0.53/32`, résolveur systemd) : le filtre IP de
/// l'unité (qui refuse le reste de 127.0.0.0/8) ne la coupe donc pas.
pub const PROXY_ADDR: SocketAddr =
    SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 53)), 3128);
pub const PROXY_URL: &str = "http://127.0.0.53:3128";

const HEAD_MAX: usize = 16 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const CONN_MAX_AGE: Duration = Duration::from_secs(600);
const MAX_CONNS: usize = 32;
/// Un navigateur ouvre bien plus de connexions qu'une commande (32 par proxy, WebSocket à part).
const MAX_CONNS_BROWSER: usize = 128;

/// Pourquoi une demande est refusée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Syntaxe de la demande ou de l'hôte.
    Syntax,
    /// Adresse IP écrite à la place d'un nom.
    IpLiteral,
    /// Nom interne ou de la machine.
    InternalName,
    /// Hôte ou port hors de la liste.
    NotAllowed,
    /// Le DNS n'a rien répondu.
    NoAddress,
    /// Le DNS a échoué.
    ResolveFailed,
    /// Une adresse de la réponse est interne.
    Address(SsrfRefusal),
    /// Un service interne résolu hors de la plage déclarée.
    OutsideRange,
    /// Un service interne qui désigne cette machine.
    ThisMachine,
    /// Aucune adresse n'a répondu.
    Unreachable,
    /// La politique de sites (`web.policy`) ; navigateur seulement.
    Site(SiteRefusal),
    /// Un port autre que 80 ou 443 sans liste d'hôtes ; navigateur seulement.
    Port,
}

impl Refusal {
    /// Texte fixe (jamais l'hôte ni la demande du client : rien d'injectable).
    pub fn text(&self) -> &'static str {
        match self {
            Refusal::Syntax => "malformed request or host",
            Refusal::IpLiteral => "IP addresses are not allowed, use a host name",
            Refusal::InternalName => "internal or local names are refused",
            Refusal::NotAllowed => "host or port not in tools.network.allow",
            Refusal::NoAddress => "the name has no address",
            Refusal::ResolveFailed => "the name could not be resolved",
            Refusal::Address(_) => "the name resolves to an internal address",
            Refusal::OutsideRange => "the internal service resolves outside its declared range",
            Refusal::ThisMachine => "the internal service is this machine",
            Refusal::Unreachable => "the host did not answer",
            Refusal::Site(SiteRefusal::Denied) => "this site is blocked by web.policy.deny",
            Refusal::Site(_) => "this site is not in web.policy.allow",
            Refusal::Port => "only ports 80 and 443 are reachable",
        }
    }
}

/// Avant toute résolution : l'hôte écrit est-il dans la liste ? `Ok` donne son nom canonique.
pub fn check_target(rules: &[HostRule], host_raw: &str, port: u16) -> Result<String, Refusal> {
    let host = public_name(host_raw)?;
    if !rules_allow(rules, &host, port) {
        return Err(Refusal::NotAllowed);
    }
    Ok(host)
}

/// Le nom canonique d'un hôte écrit, s'il est bien un nom et n'a rien d'interne.
fn public_name(host_raw: &str) -> Result<String, Refusal> {
    if parse_ip_lenient(host_raw).is_some() {
        return Err(Refusal::IpLiteral);
    }
    // Les écritures historiques d'une adresse (`2130706433`, `0x7f.1`, `127.1`) ne sont pas des
    // noms : refusées comme des adresses.
    let Some(host) = normalize_host(host_raw) else {
        let looks_numeric = host_raw
            .trim_end_matches('.')
            .rsplit('.')
            .next()
            .is_some_and(|l| {
                !l.is_empty()
                    && (l.bytes().all(|b| b.is_ascii_digit())
                        || l.to_ascii_lowercase().starts_with("0x"))
            });
        return Err(if looks_numeric {
            Refusal::IpLiteral
        } else {
            Refusal::Syntax
        });
    };
    if is_internal_name(&host) {
        return Err(Refusal::InternalName);
    }
    Ok(host)
}

/// Après la résolution : TOUTES les adresses doivent être publiques.
pub fn check_resolved(ips: &[IpAddr]) -> Result<(), Refusal> {
    if ips.is_empty() {
        return Err(Refusal::NoAddress);
    }
    for ip in ips {
        check_addr(*ip).map_err(Refusal::Address)?;
    }
    Ok(())
}

/// Un service interne : TOUTES les adresses dans sa plage, et aucune qui soit cette machine (neo lui-même).
fn check_internal(s: &InternalService, ips: &[IpAddr]) -> Result<(), Refusal> {
    if ips.is_empty() {
        return Err(Refusal::NoAddress);
    }
    for ip in ips {
        if !s.permits(*ip) {
            return Err(Refusal::OutsideRange);
        }
        // Une adresse qu'on peut lier est celle d'une interface d'ici.
        if std::net::UdpSocket::bind((*ip, 0)).is_ok() {
            return Err(Refusal::ThisMachine);
        }
    }
    Ok(())
}

/// Résolution de noms (remplaçable dans les tests).
#[async_trait::async_trait]
pub trait Resolver: Send + Sync {
    async fn resolve(&self, host: &str, port: u16) -> io::Result<Vec<IpAddr>>;
}

/// Connexion sortante (remplaçable dans les tests).
#[async_trait::async_trait]
pub trait Dialer: Send + Sync {
    async fn dial(&self, addr: SocketAddr) -> io::Result<TcpStream>;
}

pub struct SystemResolver;

#[async_trait::async_trait]
impl Resolver for SystemResolver {
    async fn resolve(&self, host: &str, port: u16) -> io::Result<Vec<IpAddr>> {
        let mut v: Vec<IpAddr> = tokio::net::lookup_host((host, port))
            .await?
            .map(|a| a.ip())
            .collect();
        v.sort();
        v.dedup();
        Ok(v)
    }
}

pub struct SystemDialer;

#[async_trait::async_trait]
impl Dialer for SystemDialer {
    async fn dial(&self, addr: SocketAddr) -> io::Result<TcpStream> {
        TcpStream::connect(addr).await
    }
}

/// Où un proxy laisse aller.
enum Reach {
    /// Les hôtes d'une liste (`tools.network: allowlist`).
    Listed(Vec<HostRule>),
    /// Le navigateur : tout site public en 80 et 443, moins ce que refuse la politique de sites et,
    /// quand la politique réseau est une liste, seulement ses hôtes.
    Browser {
        rules: Option<Vec<HostRule>>,
        sites: SitePolicy,
    },
}

pub struct Proxy {
    reach: Reach,
    /// Les services du réseau privé déclarés (jamais pour le navigateur).
    internal: Vec<InternalService>,
    resolver: Arc<dyn Resolver>,
    dialer: Arc<dyn Dialer>,
    /// The company's proxy, for tests; else the declared one.
    outbound: Option<crate::outbound::Outbound>,
}

/// Une demande lue : où aller, et ce qu'il faut renvoyer à l'hôte (HTTP clair seulement).
struct Request {
    host: String,
    port: u16,
    connect: bool,
    /// En-tête réécrit puis octets déjà lus après l'en-tête (HTTP clair).
    forward: Vec<u8>,
}

impl Proxy {
    pub fn new(rules: Vec<HostRule>) -> Proxy {
        Proxy::with(rules, Arc::new(SystemResolver), Arc::new(SystemDialer))
    }

    pub fn with(
        rules: Vec<HostRule>,
        resolver: Arc<dyn Resolver>,
        dialer: Arc<dyn Dialer>,
    ) -> Proxy {
        Proxy {
            reach: Reach::Listed(rules),
            internal: Vec::new(),
            resolver,
            dialer,
            outbound: None,
        }
    }

    /// Ajoute les services internes : un nom et un port déclarés, résolus dans leur plage seulement.
    pub fn internal(mut self, services: Vec<InternalService>) -> Proxy {
        self.internal = services;
        self
    }

    /// Passe par ce proxy d'entreprise (au lieu de celui déclaré pour le processus).
    pub fn through(mut self, proxy: crate::outbound::Outbound) -> Proxy {
        self.outbound = Some(proxy);
        self
    }

    /// Le proxy d'entreprise par lequel passe cette cible, s'il en faut un. Jamais pour un service interne.
    fn company_proxy(&self, host: &str, port: u16) -> Option<&crate::outbound::Outbound> {
        let host = normalize_host(host)?;
        if self
            .internal
            .iter()
            .any(|s| s.host == host && s.port == port)
        {
            return None;
        }
        match &self.outbound {
            Some(p) => Some(p).filter(|p| !p.is_direct(&host)),
            None => crate::outbound::for_host(&host),
        }
    }

    /// Le proxy d'un navigateur (voir [`Reach::Browser`]).
    pub fn browser(
        rules: Option<Vec<HostRule>>,
        sites: SitePolicy,
        resolver: Arc<dyn Resolver>,
        dialer: Arc<dyn Dialer>,
    ) -> Proxy {
        Proxy {
            reach: Reach::Browser { rules, sites },
            internal: Vec::new(),
            resolver,
            dialer,
            outbound: None,
        }
    }

    /// Avant toute résolution : nom écrit, listes, port.
    fn check_name(&self, host_raw: &str, port: u16) -> Result<String, Refusal> {
        match &self.reach {
            Reach::Listed(rules) => check_target(rules, host_raw, port),
            Reach::Browser { rules, sites } => {
                let host = match rules {
                    Some(r) => check_target(r, host_raw, port)?,
                    None if matches!(port, 80 | 443) => public_name(host_raw)?,
                    None => return Err(Refusal::Port),
                };
                sites.check_host(&host).map_err(Refusal::Site)?;
                Ok(host)
            }
        }
    }

    fn max_conns(&self) -> usize {
        match self.reach {
            Reach::Listed(_) => MAX_CONNS,
            Reach::Browser { .. } => MAX_CONNS_BROWSER,
        }
    }

    /// Jugement complet d'une cible : nom, liste, résolution, adresses. Renvoie les adresses
    /// vérifiées (à utiliser telles quelles).
    pub async fn authorize(&self, host_raw: &str, port: u16) -> Result<Vec<SocketAddr>, Refusal> {
        let service = normalize_host(host_raw)
            .and_then(|h| self.internal.iter().find(|s| s.host == h && s.port == port));
        let host = match service {
            Some(s) => s.host.clone(),
            None => self.check_name(host_raw, port)?,
        };
        let ips =
            match tokio::time::timeout(CONNECT_TIMEOUT, self.resolver.resolve(&host, port)).await {
                Ok(Ok(v)) => v,
                _ => return Err(Refusal::ResolveFailed),
            };
        match service {
            Some(s) => check_internal(s, &ips)?,
            None => check_resolved(&ips)?,
        }
        Ok(ips
            .into_iter()
            .map(|ip| SocketAddr::new(ip, port))
            .collect())
    }

    async fn connect(&self, addrs: &[SocketAddr]) -> Result<TcpStream, Refusal> {
        for a in addrs {
            if let Ok(Ok(s)) = tokio::time::timeout(CONNECT_TIMEOUT, self.dialer.dial(*a)).await {
                return Ok(s);
            }
        }
        Err(Refusal::Unreachable)
    }

    /// Sert une connexion cliente jusqu'à sa fin.
    pub async fn handle(&self, mut client: TcpStream) {
        let (head, extra) = match read_head(&mut client).await {
            Ok(h) => h,
            Err(_) => {
                let _ = respond(&mut client, 400, Refusal::Syntax.text()).await;
                return;
            }
        };
        let req = match parse_request(&head, extra) {
            Ok(r) => r,
            Err(r) => {
                let _ = respond(&mut client, 400, r.text()).await;
                return;
            }
        };
        let addrs = match self.authorize(&req.host, req.port).await {
            Ok(a) => a,
            Err(r) => {
                log_refusal(&req.host, req.port, &r);
                let code = if r == Refusal::Unreachable { 502 } else { 403 };
                let _ = respond(&mut client, code, r.text()).await;
                return;
            }
        };
        // The destination passed every check: the company's proxy, if any, is then asked for it by name.
        let connected = match self.company_proxy(&req.host, req.port) {
            Some(p) => p
                .tunnel(&req.host, req.port)
                .await
                .map_err(|e| e.to_string()),
            None => self.connect(&addrs).await.map_err(|r| r.text().to_owned()),
        };
        let mut upstream = match connected {
            Ok(s) => s,
            Err(why) => {
                let _ = respond(&mut client, 502, &why).await;
                return;
            }
        };
        if req.connect {
            if client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .is_err()
            {
                return;
            }
        } else if upstream.write_all(&req.forward).await.is_err() {
            return;
        }
        let _ = tokio::time::timeout(
            CONN_MAX_AGE,
            tokio::io::copy_bidirectional(&mut client, &mut upstream),
        )
        .await;
    }
}

/// Journal d'un refus : hôte et port seulement, nettoyés (jamais le chemin ni les en-têtes).
fn log_refusal(host: &str, port: u16, why: &Refusal) {
    let h: String = host
        .chars()
        .filter(|c| c.is_ascii_graphic())
        .take(80)
        .collect();
    eprintln!("neo-toolrunner: proxy refused {h}:{port}: {}", why.text());
}

async fn respond(s: &mut TcpStream, code: u16, why: &str) -> io::Result<()> {
    let reason = match code {
        400 => "Bad Request",
        403 => "Forbidden",
        _ => "Bad Gateway",
    };
    let body = format!("refused by the tool network policy: {why}\n");
    let msg = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(msg.as_bytes()).await?;
    s.shutdown().await
}

/// Lit jusqu'à la fin de l'en-tête (`\r\n\r\n`) : l'en-tête et ce qui a été lu après.
async fn read_head(s: &mut TcpStream) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let read = async {
        let mut buf = Vec::with_capacity(1024);
        let mut chunk = [0u8; 2048];
        loop {
            if let Some(p) = find(&buf, b"\r\n\r\n") {
                let extra = buf.split_off(p + 4);
                return Ok((buf, extra));
            }
            if buf.len() > HEAD_MAX {
                return Err(io::Error::other("head too large"));
            }
            let n = s.read(&mut chunk).await?;
            if n == 0 {
                return Err(io::Error::other("closed"));
            }
            buf.extend_from_slice(&chunk[..n]);
        }
    };
    tokio::time::timeout(HEAD_TIMEOUT, read)
        .await
        .map_err(|_| io::Error::other("timeout"))?
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

/// `hôte:port` d'un CONNECT (IPv6 entre crochets), ou `hôte` + port par défaut.
pub fn split_authority(a: &str, default_port: Option<u16>) -> Result<(String, u16), Refusal> {
    let (h, p) = if let Some(rest) = a.strip_prefix('[') {
        let (h, after) = rest.split_once(']').ok_or(Refusal::Syntax)?;
        match after.strip_prefix(':') {
            Some(p) => (format!("[{h}]"), Some(p)),
            None if after.is_empty() => (format!("[{h}]"), None),
            None => return Err(Refusal::Syntax),
        }
    } else {
        match a.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (a.to_string(), None),
        }
    };
    if h.is_empty()
        || (!h.starts_with('[') && h.contains(['@', '/', '\\', ' ', '\t', '?', '#', '%']))
    {
        return Err(Refusal::Syntax);
    }
    let port = match (p, default_port) {
        (Some(p), _) => {
            if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Refusal::Syntax);
            }
            match p.parse::<u32>() {
                Ok(n) if (1..=65535).contains(&n) => n as u16,
                _ => return Err(Refusal::Syntax),
            }
        }
        (None, Some(d)) => d,
        (None, None) => return Err(Refusal::Syntax),
    };
    Ok((h, port))
}

fn parse_request(head: &[u8], extra: Vec<u8>) -> Result<Request, Refusal> {
    let text = std::str::from_utf8(head).map_err(|_| Refusal::Syntax)?;
    if text.contains('\0') {
        return Err(Refusal::Syntax);
    }
    let mut lines = text.split("\r\n");
    let first = lines.next().ok_or(Refusal::Syntax)?;
    let mut parts = first.split(' ');
    let (method, target, version) = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(m), Some(t), Some(v), None) if !m.is_empty() && !t.is_empty() => (m, t, v),
        _ => return Err(Refusal::Syntax),
    };
    if !matches!(version, "HTTP/1.0" | "HTTP/1.1") {
        return Err(Refusal::Syntax);
    }
    if method == "CONNECT" {
        let (host, port) = split_authority(target, None)?;
        return Ok(Request {
            host,
            port,
            connect: true,
            forward: Vec::new(),
        });
    }
    if !method.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(Refusal::Syntax);
    }
    // Forme absolue : seulement `http://` (le HTTPS passe par CONNECT).
    let rest = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("HTTP://"))
        .ok_or(Refusal::Syntax)?;
    let (authority, path): (&str, String) = match rest.find(['/', '?', '#']) {
        Some(i) if rest.as_bytes()[i] == b'/' => (&rest[..i], rest[i..].to_string()),
        Some(i) => (&rest[..i], format!("/{}", &rest[i..])),
        None => (rest, "/".to_string()),
    };
    let (host, port) = split_authority(authority, Some(80))?;
    let mut out = format!("{method} {path} HTTP/1.1\r\nHost: {authority}\r\n");
    for l in lines {
        if l.is_empty() {
            continue;
        }
        let name = l
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        // En-têtes de connexion et de proxy : retirés (`Host` réécrit ci-dessus).
        if matches!(
            name.as_str(),
            "host"
                | "connection"
                | "proxy-connection"
                | "proxy-authorization"
                | "keep-alive"
                | "upgrade"
                | "te"
                | "trailer"
        ) {
            continue;
        }
        if l.contains(['\r', '\n']) || !l.contains(':') {
            return Err(Refusal::Syntax);
        }
        out.push_str(l);
        out.push_str("\r\n");
    }
    out.push_str("Connection: close\r\n\r\n");
    let mut forward = out.into_bytes();
    forward.extend_from_slice(&extra);
    Ok(Request {
        host,
        port,
        connect: false,
        forward,
    })
}

/// Le proxy en marche : les connexions et l'écoute s'arrêtent avec lui (fin de l'appel).
pub struct ProxyHandle {
    task: tokio::task::JoinHandle<()>,
}

impl Drop for ProxyHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Sert `listener` (un socket d'écoute déjà créé, non bloquant) avec `proxy`.
pub fn serve(listener: TcpListener, proxy: Arc<Proxy>) -> ProxyHandle {
    let task = tokio::spawn(async move {
        let slots = Arc::new(Semaphore::new(proxy.max_conns()));
        let mut conns = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { continue };
                    let Ok(permit) = slots.clone().try_acquire_owned() else {
                        // Trop de connexions : refusée, sans lire.
                        drop(stream);
                        continue;
                    };
                    let proxy = proxy.clone();
                    conns.spawn(async move {
                        proxy.handle(stream).await;
                        drop(permit);
                    });
                }
                Some(_) = conns.join_next(), if !conns.is_empty() => {}
            }
        }
        // `conns` est abandonné avec la tâche : ses connexions s'arrêtent.
    });
    ProxyHandle { task }
}
