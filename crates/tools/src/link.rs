//! The link between the server and a tool daemon that runs in ANOTHER pod (`tools.mode` of the Helm chart).
//!
//! Neither end changes: the server still opens a Unix socket, the daemon still serves one and still checks the uid
//! of its peer. Between the two, `neo-link dial` (server's pod) carries the bytes to `neo-link serve` (tools' pod)
//! over TLS, each end proving who it is:
//! - the tools' end only takes a client whose certificate comes from the SERVER's authority;
//! - the server's end only talks to a certificate of the TOOLS' authority, for the name [`TOOLS_NAME`].
//!
//! Two authorities, so that the key of a tools' pod opens no other tools' pod. The commands of the agent run in
//! another container, under another uid: they see neither the keys nor the socket.
//! Threat model: `docs/fr/contributing/security/threat-model-tools-pods.md`.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::sync::Semaphore;
use tokio_rustls::{client, TlsAcceptor, TlsConnector};

/// The name every tools' certificate carries, whatever the address of its pod.
pub const TOOLS_NAME: &str = "neo-tools";
/// Connections carried at once by one end: the daemon itself serves four.
const MAX_CONNECTIONS: usize = 8;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

fn bad(what: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

/// `tls.crt`, `tls.key` (this end) and `ca.crt` (the authority of the OTHER end) of a mounted Secret.
struct Identity {
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    peers: Arc<RootCertStore>,
}

fn identity(dir: &Path) -> io::Result<Identity> {
    let certs = |name: &str| -> io::Result<Vec<CertificateDer<'static>>> {
        let path = dir.join(name);
        let found = CertificateDer::pem_file_iter(&path)
            .and_then(Iterator::collect::<Result<Vec<_>, _>>)
            .map_err(|e| bad(format!("{}: {e}", path.display())))?;
        if found.is_empty() {
            return Err(bad(format!("{}: no certificate", path.display())));
        }
        Ok(found)
    };
    let mut peers = RootCertStore::empty();
    for c in certs("ca.crt")? {
        peers.add(c).map_err(bad)?;
    }
    let key = dir.join("tls.key");
    Ok(Identity {
        chain: certs("tls.crt")?,
        // The message names the file, never what is in it.
        key: PrivateKeyDer::from_pem_file(&key)
            .map_err(|_| bad(format!("{}: unreadable key", key.display())))?,
        peers: Arc::new(peers),
    })
}

#[allow(
    deprecated,
    reason = "ring like the rest of neo; it only lacks post-quantum key exchange"
)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The tools' end: a client without a certificate of the server's authority is refused in the handshake.
pub fn server_config(dir: &Path) -> io::Result<Arc<ServerConfig>> {
    let id = identity(dir)?;
    let verifier = WebPkiClientVerifier::builder_with_provider(id.peers, provider())
        .build()
        .map_err(bad)?;
    let config = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(bad)?
        .with_client_cert_verifier(verifier)
        .with_single_cert(id.chain, id.key)
        .map_err(bad)?;
    Ok(Arc::new(config))
}

/// The server's end.
pub fn client_config(dir: &Path) -> io::Result<Arc<ClientConfig>> {
    let id = identity(dir)?;
    let config = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(bad)?
        .with_root_certificates(id.peers)
        .with_client_auth_cert(id.chain, id.key)
        .map_err(bad)?;
    Ok(Arc::new(config))
}

/// A pod that vanishes without closing (its node lost) is noticed in about a minute.
fn keep_alive(stream: &TcpStream) {
    use std::os::fd::AsRawFd;
    let _ = stream.set_nodelay(true);
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut options = vec![(libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1)];
    #[cfg(target_os = "linux")]
    options.extend([
        (libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, 30),
        (libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, 10),
        (libc::IPPROTO_TCP, libc::TCP_KEEPCNT, 3),
        (libc::IPPROTO_TCP, libc::TCP_USER_TIMEOUT, 60_000),
    ]);
    for (level, name, value) in options {
        let value: libc::c_int = value;
        // SAFETY: a live descriptor, and a pointer to a c_int with its size.
        unsafe {
            libc::setsockopt(
                stream.as_raw_fd(),
                level,
                name,
                std::ptr::from_ref(&value).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }
}

/// Carries the connections of `listener` to the daemon's socket `target`, forever.
pub async fn serve(listener: TcpListener, target: PathBuf, tls: Arc<ServerConfig>) {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let acceptor = TlsAcceptor::from(tls);
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let (acceptor, target) = (acceptor.clone(), target.clone());
        tokio::spawn(async move {
            let _permit = permit;
            keep_alive(&stream);
            let Ok(Ok(mut far)) =
                tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await
            else {
                return;
            };
            if let Ok(mut near) = UnixStream::connect(&target).await {
                let _ = tokio::io::copy_bidirectional(&mut far, &mut near).await;
            }
        });
    }
}

/// One connection to the tools' end at `address` (`host:port`). Its certificate is proven here; a refusal of OURS only
/// shows on the first read (TLS 1.3), so [`answers`] is what tells that a daemon is there.
pub async fn dial(
    address: &str,
    tls: &Arc<ClientConfig>,
) -> io::Result<client::TlsStream<TcpStream>> {
    tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        let stream = TcpStream::connect(address).await?;
        keep_alive(&stream);
        let name = ServerName::try_from(TOOLS_NAME).map_err(bad)?;
        TlsConnector::from(tls.clone()).connect(name, stream).await
    })
    .await
    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

/// Does the daemon behind `address` answer a `Ping`?
pub async fn answers(address: &str, tls: &Arc<ClientConfig>) -> bool {
    let ask = async {
        let mut far = dial(address, tls).await.ok()?;
        let ping = crate::wire::encode(&crate::wire::Request::Ping {}).ok()?;
        far.write_all(&ping).await.ok()?;
        let mut line = Vec::new();
        BufReader::new(far)
            .take(4096)
            .read_until(b'\n', &mut line)
            .await
            .ok()?;
        matches!(
            crate::wire::Response::parse(&line),
            Ok(crate::wire::Response::Pong)
        )
        .then_some(())
    };
    matches!(
        tokio::time::timeout(HANDSHAKE_TIMEOUT, ask).await,
        Ok(Some(()))
    )
}

/// The socket `path`, for the server's uid only. One left by a previous run is replaced.
pub fn bind(path: &Path) -> io::Result<UnixListener> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Is the peer of `stream` this very uid? Every process of the server's end runs under the server's.
pub(crate) fn same_uid(stream: &UnixStream) -> bool {
    // SAFETY: geteuid has no precondition.
    stream
        .peer_cred()
        .is_ok_and(|c| c.uid() == unsafe { libc::geteuid() })
}

/// Carries the connections of `listener` to the tools' end at `address`, forever. When it cannot be reached the
/// connection is closed at once, and the server tries again like with a daemon that is down.
pub async fn forward(listener: UnixListener, address: String, tls: Arc<ClientConfig>) {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let Ok((mut near, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            continue;
        };
        if !same_uid(&near) {
            continue;
        }
        let (address, tls) = (address.clone(), tls.clone());
        tokio::spawn(async move {
            let _permit = permit;
            if let Ok(mut far) = dial(&address, &tls).await {
                let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
            }
        });
    }
}
