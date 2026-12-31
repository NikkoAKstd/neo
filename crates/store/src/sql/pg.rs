//! La connexion PostgreSQL : un client `tokio-postgres` piloté depuis du code synchrone.
//!
//! Le store appelle la base depuis `spawn_blocking` (et `Store::open` depuis un contexte async).
//! Chaque requête est donc confiée au runtime dédié de la base ([`PgRuntime`], un fil à lui) et
//! son résultat attendu sur un canal : jamais de `block_on` dans un runtime déjà actif.

use super::translate::{bind, translate};
use super::{ffi, Error, Result};
use neo_core::llm::{AzureWorkload, ClientCredentials, Grant, OAuthParams, TokenSource};
use rusqlite::types::Value;
use std::future::Future;
use std::sync::Arc;
use tokio_postgres::config::{Host, SslMode};
use tokio_postgres::{SimpleQueryMessage, SimpleQueryRow};

/// Le verrou consultatif des changements de schéma (migrations, extensions) : deux serveurs qui
/// démarrent ensemble sur une base vide ne les font pas en même temps.
pub const SCHEMA_LOCK: i64 = 0x4845_524d_0001;

/// Le verrou consultatif des transactions d'écriture (l'équivalent de `BEGIN IMMEDIATE`).
pub const WRITE_LOCK: i64 = 0x4845_524d_0002;

/// Le verrou consultatif du serveur actif (voir `ha`).
pub const LEADER_LOCK: i64 = 0x4845_524d_0003;

/// Le runtime qui fait tourner les connexions PostgreSQL d'un store.
pub struct PgRuntime {
    rt: Option<tokio::runtime::Runtime>,
}

impl PgRuntime {
    pub fn new() -> std::io::Result<Arc<PgRuntime>> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("neo-pg")
            .enable_all()
            .build()?;
        Ok(Arc::new(PgRuntime { rt: Some(rt) }))
    }

    /// Exécute `fut` sur le runtime de la base et attend son résultat (bloquant).
    pub fn block<T: Send + 'static>(&self, fut: impl Future<Output = T> + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.rt.as_ref().expect("runtime").spawn(async move {
            let _ = tx.send(fut.await);
        });
        rx.recv().expect("the database runtime stopped")
    }
}

impl Drop for PgRuntime {
    fn drop(&mut self) {
        // Peut être abandonné depuis un contexte async : jamais d'arrêt bloquant.
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

/// Whether the identity named by `url` (`neo_identity`) gets a token: `None` when the URL names
/// none. Ok carries who it is.
pub async fn check_identity(url: &str) -> Option<std::result::Result<String, String>> {
    if !url.contains("neo_identity=") {
        return None;
    }
    let id = match PgTarget::parse(url) {
        Ok(target) => target.identity?,
        Err(e) => return Some(Err(e)),
    };
    Some(match id.token.token().await {
        Ok(_) => Ok(id.who.clone()),
        Err(e) => Err(format!("{}: {e}", id.who)),
    })
}

/// Les réglages de connexion, tirés d'une URL `postgres://…`. En plus des options de
/// `tokio-postgres`, `sslrootcert=<fichier PEM>` ajoute une autorité de certification (une base
/// gérée dont le certificat n'est pas signé par une autorité publique), et `neo_identity=azure` (ou
/// `google`) remplace le mot de passe par un jeton de l'identité de la machine, redemandé quand il
/// expire.
#[derive(Clone)]
pub struct PgTarget {
    config: tokio_postgres::Config,
    root_cert: Option<std::path::PathBuf>,
    schema: Option<String>,
    identity: Option<Arc<Identity>>,
}

/// The identity that stands for the password.
struct Identity {
    /// Said in errors, never the token.
    who: String,
    token: ClientCredentials,
}

/// What Azure Database for PostgreSQL wants a token for.
const AZURE_PG_SCOPE: &str = "https://ossrdbms-aad.database.windows.net/.default";
/// The metadata server of Google Cloud, asked for a token Cloud SQL accepts.
const GOOGLE_PG_TOKEN: &str = "http://metadata.google.internal/computeMetadata/v1/instance/\
     service-accounts/default/token?scopes=https://www.googleapis.com/auth/sqlservice.login";

impl Identity {
    fn new(kind: &str) -> std::result::Result<Identity, String> {
        let (who, params) = match kind {
            "azure" => {
                let w = AzureWorkload::from_env(|n| std::env::var(n).ok())
                    .map_err(|e| format!("neo_identity=azure: {e}"))?;
                (
                    format!("Azure identity {} (tenant {})", w.client_id, w.tenant_id),
                    w.oauth(AZURE_PG_SCOPE),
                )
            }
            "google" => (
                "Google identity of this machine".to_owned(),
                OAuthParams {
                    grant: Grant::GoogleMetadata,
                    token_url: GOOGLE_PG_TOKEN.into(),
                    ..OAuthParams::default()
                },
            ),
            other => {
                return Err(format!(
                    "neo_identity is `azure` or `google`, not {other:?}"
                ))
            }
        };
        Ok(Identity {
            who,
            token: ClientCredentials::new(params, Arc::new(|| None)),
        })
    }
}

impl PgTarget {
    pub fn parse(url: &str) -> std::result::Result<PgTarget, String> {
        let mut root_cert = None;
        let mut identity = None;
        let mut cleaned = url.to_owned();
        if let Ok(mut u) = url::Url::parse(url) {
            let pairs: Vec<(String, String)> = u
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            if pairs
                .iter()
                .any(|(k, _)| k == "sslrootcert" || k == "neo_identity")
            {
                u.query_pairs_mut().clear();
                for (k, v) in &pairs {
                    if k == "sslrootcert" {
                        root_cert = Some(std::path::PathBuf::from(v));
                    } else if k == "neo_identity" {
                        identity = Some(Arc::new(Identity::new(v)?));
                    } else {
                        u.query_pairs_mut().append_pair(k, v);
                    }
                }
                if u.query() == Some("") {
                    u.set_query(None);
                }
                cleaned = u.to_string();
            }
        }
        let mut config: tokio_postgres::Config = cleaned
            .parse()
            .map_err(|e| format!("invalid PostgreSQL URL: {e}"))?;
        // A token is a password anyone can replay for an hour: it only travels encrypted, except to
        // this very machine (a local proxy of the provider).
        if identity.is_some() && !config.get_hosts().iter().all(on_this_machine) {
            config.ssl_mode(SslMode::Require);
        }
        Ok(PgTarget {
            config,
            root_cert,
            schema: None,
            identity,
        })
    }

    /// Travaille dans le schéma `name` (créé s'il manque) plutôt que dans `public`.
    pub fn set_schema(&mut self, name: &str) -> std::result::Result<(), String> {
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return Err(format!("invalid schema name {name:?}"));
        }
        self.schema = Some(name.to_owned());
        Ok(())
    }

    fn tls(&self) -> std::result::Result<tokio_postgres_rustls::MakeRustlsConnect, String> {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        if let Some(path) = &self.root_cert {
            use rustls::pki_types::pem::PemObject;
            let certs = rustls::pki_types::CertificateDer::pem_file_iter(path)
                .map_err(|e| format!("sslrootcert {}: {e}", path.display()))?;
            for c in certs {
                let c = c.map_err(|e| format!("sslrootcert {}: {e}", path.display()))?;
                roots
                    .add(c)
                    .map_err(|e| format!("sslrootcert {}: {e}", path.display()))?;
            }
        }
        #[expect(
            deprecated,
            reason = "ring like the rest of neo; it only lacks post-quantum key exchange"
        )]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(tokio_postgres_rustls::MakeRustlsConnect::new(cfg))
    }

    /// Ouvre une connexion (la tâche qui la fait vivre tourne sur le runtime courant).
    pub async fn connect(&self) -> std::result::Result<tokio_postgres::Client, String> {
        self.connect_watched().await.map(|(c, _)| c)
    }

    /// Comme [`PgTarget::connect`], avec la tâche de la connexion : elle se termine dès que la
    /// connexion est fermée (par le serveur, le réseau ou nous).
    pub async fn connect_watched(
        &self,
    ) -> std::result::Result<(tokio_postgres::Client, tokio::task::JoinHandle<()>), String> {
        let tls = self.tls()?;
        let (client, conn) = match &self.identity {
            None => self.config.connect(tls).await.map_err(|e| describe(&e))?,
            Some(id) => {
                let token = id
                    .token
                    .token()
                    .await
                    .map_err(|e| format!("{}: {e}", id.who))?;
                let mut config = self.config.clone();
                config.password(token);
                match config.connect(tls).await {
                    Ok(connected) => connected,
                    Err(e) => {
                        // Refused by the database: the next try asks for a new token.
                        id.token.invalidate().await;
                        return Err(format!("{}: {}", id.who, describe(&e)));
                    }
                }
            }
        };
        let task = tokio::spawn(async move {
            let _ = conn.await;
        });
        let client = self.prepare(client).await?;
        Ok((client, task))
    }

    async fn prepare(
        &self,
        client: tokio_postgres::Client,
    ) -> std::result::Result<tokio_postgres::Client, String> {
        client
            .batch_execute(
                "SET standard_conforming_strings = on; SET TIME ZONE 'UTC'; \
                 SET client_min_messages = warning",
            )
            .await
            .map_err(|e| describe(&e))?;
        if let Some(schema) = &self.schema {
            // The same lock as the migrations: both may create the extensions. One statement per
            // call: a batch is one implicit transaction, which would unlock before committing.
            for stmt in [
                format!("SELECT pg_advisory_lock({SCHEMA_LOCK})"),
                "CREATE EXTENSION IF NOT EXISTS citext SCHEMA public".to_owned(),
                "CREATE EXTENSION IF NOT EXISTS pg_trgm SCHEMA public".to_owned(),
                format!("SELECT pg_advisory_unlock({SCHEMA_LOCK})"),
                format!("CREATE SCHEMA IF NOT EXISTS {schema}"),
                format!("SET search_path TO {schema}, public"),
            ] {
                client
                    .batch_execute(&stmt)
                    .await
                    .map_err(|e| describe(&e))?;
            }
        }
        Ok(client)
    }
}

fn on_this_machine(host: &Host) -> bool {
    match host {
        Host::Tcp(h) => h == "localhost" || h == "127.0.0.1" || h == "::1",
        #[cfg(unix)]
        Host::Unix(_) => true,
    }
}

/// Une connexion PostgreSQL du store.
pub struct PgConn {
    client: Arc<tokio_postgres::Client>,
    rt: Arc<PgRuntime>,
    target: Arc<PgTarget>,
}

/// How long opening a closed connection again may take: the caller waits.
const REOPEN_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Une ligne lue par le protocole simple : du texte ou NULL par colonne.
pub struct PgRow(SimpleQueryRow);

impl PgRow {
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn value(&self, i: usize) -> Option<&str> {
        self.0.get(i)
    }
    pub fn name(&self, i: usize) -> &str {
        self.0.columns().get(i).map_or("", |c| c.name())
    }
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.0.columns().iter().position(|c| c.name() == name)
    }
}

/// Le message d'une erreur de connexion, avec celui du serveur quand il y en a un.
fn describe(e: &tokio_postgres::Error) -> String {
    match e.as_db_error() {
        Some(db) => format!("PostgreSQL: {} ({})", db.message(), db.code().code()),
        None => format!("PostgreSQL: {e}"),
    }
}

pub(crate) fn unsupported(what: &str) -> Error {
    Error::SqliteFailure(
        ffi::Error::new(ffi::SQLITE_MISUSE),
        Some(format!("{what} is SQLite-only")),
    )
}

/// Une erreur PostgreSQL, sous la forme de l'erreur SQLite équivalente.
fn to_error(e: &tokio_postgres::Error, sql: &str) -> Error {
    let (code, msg) = match e.as_db_error() {
        Some(db) => {
            let code = match db.code().code() {
                "23505" => ffi::SQLITE_CONSTRAINT_UNIQUE,
                "23503" => ffi::SQLITE_CONSTRAINT_FOREIGNKEY,
                "23502" => ffi::SQLITE_CONSTRAINT_NOTNULL,
                "23514" => ffi::SQLITE_CONSTRAINT_CHECK,
                "40001" | "40P01" | "55P03" => ffi::SQLITE_BUSY,
                _ => ffi::SQLITE_ERROR,
            };
            (
                code,
                format!("{} ({}) in: {}", db.message(), db.code().code(), short(sql)),
            )
        }
        None => (ffi::SQLITE_IOERR, format!("PostgreSQL: {e}")),
    };
    Error::SqliteFailure(ffi::Error::new(code), Some(msg))
}

fn short(sql: &str) -> String {
    sql.chars().take(2000).collect()
}

pub fn unhex(h: &str) -> Option<Vec<u8>> {
    if !h.len().is_multiple_of(2) {
        return None;
    }
    (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(h.get(i..i + 2)?, 16).ok())
        .collect()
}

impl PgConn {
    pub fn open(target: &PgTarget, rt: Arc<PgRuntime>) -> std::result::Result<PgConn, String> {
        let t = target.clone();
        let client = rt.block(async move { t.connect().await })?;
        Ok(PgConn {
            client: Arc::new(client),
            rt,
            target: Arc::new(target.clone()),
        })
    }

    /// Opens the connection again if it was closed (a restart, a failover or an idle limit of the database). When that
    /// fails, it stays closed: the next query says so, and the one after tries again.
    pub fn reopen_if_closed(&mut self) {
        if !self.client.is_closed() {
            return;
        }
        let target = self.target.clone();
        let opened = self.rt.block(async move {
            let open = async {
                let client = target.connect().await?;
                crate::ha::still_active(&client).await?;
                Ok::<_, String>(client)
            };
            tokio::time::timeout(REOPEN_WAIT, open).await
        });
        if let Ok(Ok(client)) = opened {
            self.client = Arc::new(client);
        }
    }

    fn run(&self, text: String) -> Result<Vec<SimpleQueryMessage>> {
        let c = self.client.clone();
        let q = text.clone();
        self.rt
            .block(async move { c.simple_query(&q).await })
            .map_err(|e| to_error(&e, &text))
    }

    fn render(sql: &str, v: &[Value]) -> Result<String> {
        bind(&translate(sql), v).map_err(|m| Error::ToSqlConversionFailure(m.into()))
    }

    pub fn execute(&self, sql: &str, v: &[Value]) -> Result<usize> {
        let msgs = self.run(Self::render(sql, v)?)?;
        let n = msgs
            .iter()
            .rev()
            .find_map(|m| match m {
                SimpleQueryMessage::CommandComplete(n) => Some(*n),
                _ => None,
            })
            .unwrap_or(0);
        Ok(usize::try_from(n).unwrap_or(usize::MAX))
    }

    pub fn query(&self, sql: &str, v: &[Value]) -> Result<Vec<PgRow>> {
        let msgs = self.run(Self::render(sql, v)?)?;
        Ok(msgs
            .into_iter()
            .filter_map(|m| match m {
                SimpleQueryMessage::Row(r) => Some(PgRow(r)),
                _ => None,
            })
            .collect())
    }

    /// Plusieurs instructions d'un coup, sans paramètre (migrations, `BEGIN`/`COMMIT`). Le texte
    /// est envoyé tel quel s'il n'est pas du SQLite à traduire (les schémas PostgreSQL).
    pub fn batch(&self, sql: &str) -> Result<()> {
        let text = Self::render(sql, &[])?;
        self.run(text).map(drop)
    }

    /// Du SQL PostgreSQL natif, sans traduction (schéma, verrous).
    pub fn native(&self, sql: &str) -> Result<Vec<PgRow>> {
        Ok(self
            .run(sql.to_owned())?
            .into_iter()
            .filter_map(|m| match m {
                SimpleQueryMessage::Row(r) => Some(PgRow(r)),
                _ => None,
            })
            .collect())
    }

    pub fn lastval(&self) -> i64 {
        self.native("SELECT lastval()")
            .ok()
            .and_then(|r| {
                r.first()
                    .and_then(|r| r.value(0))
                    .and_then(|s| s.parse().ok())
            })
            .unwrap_or(0)
    }
}
