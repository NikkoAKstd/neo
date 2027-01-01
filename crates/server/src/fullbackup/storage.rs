//! Where the copies go: a mounted folder, a storage that speaks S3, Azure Blob Storage or Google
//! Cloud Storage. Four things only: write a copy whole, list them, read one back, delete one.
//!
//! An object is written by one request: it exists whole or not at all. In a folder, the copy is
//! written under another name and renamed.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hmac::{Hmac, Mac};
use neo_core::llm::{AzureWorkload, ClientCredentials, Grant, OAuthParams, TokenSource as _};
use neo_store::config::FullBackupSettings;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{err, Error, Result};

/// One request writes a copy: S3 and Azure stop there.
pub const MAX_OBJECT: u64 = 5_000_000_000;

const AZURE_SCOPE: &str = "https://storage.azure.com/.default";
const AZURE_VERSION: &str = "2021-08-06";
const GOOGLE_TOKEN: &str = "http://metadata.google.internal/computeMetadata/v1/instance/\
     service-accounts/default/token?scopes=https://www.googleapis.com/auth/devstorage.read_write";

/// A copy found on the storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    /// Name without the prefix.
    pub name: String,
    pub size: u64,
}

enum Auth {
    /// AWS signature version 4.
    Keys {
        id: String,
        secret: String,
        session: Option<String>,
        region: String,
    },
    Identity(ClientCredentials),
    /// An Azure shared access signature, appended to the query.
    Sas(String),
}

enum Kind {
    Folder(PathBuf),
    /// `base` holds the bucket or the container.
    S3 {
        base: String,
        prefix: String,
    },
    Azure {
        base: String,
        prefix: String,
    },
}

pub struct Storage {
    kind: Kind,
    auth: Option<Auth>,
    http: reqwest::Client,
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}/{name}")
    }
}

fn identity(params: OAuthParams) -> Auth {
    Auth::Identity(ClientCredentials::new(params, Arc::new(|| None)))
}

impl Storage {
    /// From the settings; the keys are read by `secret` (the environment or `.env`).
    pub fn open(
        cfg: &FullBackupSettings,
        secret: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Storage> {
        let to = cfg
            .to
            .as_deref()
            .ok_or_else(|| Error("backup.full.to is not set".into()))?;
        let http = neo_core::outbound::client_builder()
            .connect_timeout(std::time::Duration::from_secs(20))
            .read_timeout(std::time::Duration::from_secs(300))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(err)?;
        let Some((scheme, rest)) = to.split_once("://") else {
            return Ok(Storage {
                kind: Kind::Folder(PathBuf::from(to)),
                auth: None,
                http,
            });
        };
        let (first, rest) = rest.split_once('/').unwrap_or((rest, ""));
        let endpoint = cfg.endpoint.as_deref().map(|e| e.trim_end_matches('/'));
        let (kind, auth) = match scheme {
            "s3" => {
                let region = cfg.region.clone();
                let base = endpoint
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("https://s3.{region}.amazonaws.com"));
                let need = |n: &str| {
                    secret(n).ok_or_else(|| Error(format!("{n} is not set (environment or .env)")))
                };
                (
                    Kind::S3 {
                        base: format!("{base}/{first}"),
                        prefix: rest.trim_matches('/').to_owned(),
                    },
                    Auth::Keys {
                        id: need("AWS_ACCESS_KEY_ID")?,
                        secret: need("AWS_SECRET_ACCESS_KEY")?,
                        session: secret("AWS_SESSION_TOKEN"),
                        region,
                    },
                )
            }
            "gs" => {
                let base = endpoint.unwrap_or("https://storage.googleapis.com");
                (
                    Kind::S3 {
                        base: format!("{base}/{first}"),
                        prefix: rest.trim_matches('/').to_owned(),
                    },
                    identity(OAuthParams {
                        grant: Grant::GoogleMetadata,
                        token_url: GOOGLE_TOKEN.into(),
                        ..OAuthParams::default()
                    }),
                )
            }
            "azure" => {
                let (container, prefix) = rest.split_once('/').unwrap_or((rest, ""));
                if container.is_empty() {
                    return Err(Error(
                        "backup.full.to: azure://<account>/<container>[/<prefix>]".into(),
                    ));
                }
                let base = endpoint
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("https://{first}.blob.core.windows.net"));
                let auth = match secret("AZURE_STORAGE_SAS_TOKEN") {
                    Some(sas) => Auth::Sas(sas.trim_start_matches('?').to_owned()),
                    None => {
                        let w =
                            AzureWorkload::from_env(|n| std::env::var(n).ok()).map_err(|e| {
                                Error(format!(
                                    "no AZURE_STORAGE_SAS_TOKEN and no identity of the server: {e}"
                                ))
                            })?;
                        identity(w.oauth(AZURE_SCOPE))
                    }
                };
                (
                    Kind::Azure {
                        base: format!("{base}/{container}"),
                        prefix: prefix.trim_matches('/').to_owned(),
                    },
                    auth,
                )
            }
            other => return Err(Error(format!("backup.full.to: unknown storage {other}://"))),
        };
        Ok(Storage {
            kind,
            auth: Some(auth),
            http,
        })
    }

    async fn send(
        &self,
        method: reqwest::Method,
        url: &str,
        mut headers: Vec<(&'static str, String)>,
        body: Option<(reqwest::Body, u64)>,
        payload_sha256: &str,
    ) -> Result<reqwest::Response> {
        let mut url = url::Url::parse(url).map_err(err)?;
        match &self.auth {
            Some(Auth::Keys {
                id,
                secret,
                session,
                region,
            }) => {
                let now = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
                let host = match (url.host_str(), url.port()) {
                    (Some(h), Some(p)) => format!("{h}:{p}"),
                    (h, _) => h.unwrap_or_default().to_owned(),
                };
                let mut signed = vec![
                    ("host", host),
                    ("x-amz-content-sha256", payload_sha256.to_owned()),
                    ("x-amz-date", now.clone()),
                ];
                if let Some(t) = session {
                    signed.push(("x-amz-security-token", t.clone()));
                }
                let auth = sign_v4(
                    id,
                    secret,
                    region,
                    "s3",
                    method.as_str(),
                    &url,
                    &signed,
                    payload_sha256,
                    &now,
                )?;
                headers.extend(signed.into_iter().filter(|(n, _)| *n != "host"));
                headers.push(("authorization", auth));
            }
            Some(Auth::Identity(c)) => {
                let token = c
                    .token()
                    .await
                    .map_err(|e| Error(format!("no token for the storage: {e}")))?;
                headers.push(("authorization", format!("Bearer {token}")));
            }
            Some(Auth::Sas(sas)) => {
                let q = match url.query() {
                    Some(q) => format!("{q}&{sas}"),
                    None => sas.clone(),
                };
                url.set_query(Some(&q));
            }
            None => {}
        }
        if matches!(self.kind, Kind::Azure { .. }) {
            headers.push(("x-ms-version", AZURE_VERSION.to_owned()));
        }
        let mut req = self.http.request(method.clone(), url);
        for (n, v) in headers {
            req = req.header(n, v);
        }
        if let Some((body, len)) = body {
            req = req.header(reqwest::header::CONTENT_LENGTH, len).body(body);
        }
        // The URL may carry a signature: never in a message.
        let res = req
            .send()
            .await
            .map_err(|e| Error(format!("the storage does not answer: {}", e.without_url())))?;
        if !res.status().is_success() {
            let status = res.status();
            let text = res.text().await.unwrap_or_default();
            let why = tag(&text, "Code")
                .or_else(|| tag(&text, "Message"))
                .unwrap_or_default();
            return Err(Error(format!(
                "the storage refused ({method}): {status} {why}"
            )));
        }
        Ok(res)
    }

    /// Writes the file `from` as `name`. Never over another copy: the names carry their time.
    pub async fn put(&self, name: &str, from: &Path) -> Result<()> {
        let size = tokio::fs::metadata(from).await.map_err(err)?.len();
        match &self.kind {
            Kind::Folder(dir) => {
                tokio::fs::create_dir_all(dir).await.map_err(err)?;
                let (part, target) = (dir.join(format!("{name}.part")), dir.join(name));
                if tokio::fs::try_exists(&target).await.map_err(err)? {
                    return Err(Error(format!("{name} is already there")));
                }
                let written = async {
                    tokio::fs::copy(from, &part).await.map_err(err)?;
                    let f = tokio::fs::File::open(&part).await.map_err(err)?;
                    f.sync_all().await.map_err(err)?;
                    tokio::fs::rename(&part, &target).await.map_err(err)
                }
                .await;
                if written.is_err() {
                    let _ = tokio::fs::remove_file(&part).await;
                }
                written
            }
            Kind::S3 { base, prefix } | Kind::Azure { base, prefix } => {
                if size > MAX_OBJECT {
                    return Err(Error(format!(
                        "the archive is {size} bytes, more than one request can write ({MAX_OBJECT})"
                    )));
                }
                let sha = file_sha256(from).await?;
                let url = format!("{base}/{}", encode_path(&join(prefix, name)));
                let mut headers = Vec::new();
                if matches!(self.kind, Kind::Azure { .. }) {
                    headers.push(("x-ms-blob-type", "BlockBlob".to_owned()));
                }
                let file = tokio::fs::File::open(from).await.map_err(err)?;
                self.send(
                    reqwest::Method::PUT,
                    &url,
                    headers,
                    Some((reqwest::Body::from(file), size)),
                    &sha,
                )
                .await
                .map(drop)
            }
        }
    }

    /// The copies of neo under the prefix, the oldest first.
    pub async fn list(&self) -> Result<Vec<Object>> {
        let mut found = Vec::new();
        match &self.kind {
            Kind::Folder(dir) => {
                let mut rd = match tokio::fs::read_dir(dir).await {
                    Ok(rd) => rd,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(found),
                    Err(e) => return Err(err(e)),
                };
                while let Some(e) = rd.next_entry().await.map_err(err)? {
                    let meta = e.metadata().await.map_err(err)?;
                    if meta.is_file() {
                        found.push(Object {
                            name: e.file_name().to_string_lossy().into_owned(),
                            size: meta.len(),
                        });
                    }
                }
            }
            Kind::S3 { base, prefix } | Kind::Azure { base, prefix } => {
                let azure = matches!(self.kind, Kind::Azure { .. });
                let under = join(prefix, "neo-");
                let mut next: Option<String> = None;
                loop {
                    let mut url = url::Url::parse(base).map_err(err)?;
                    {
                        let mut q = url.query_pairs_mut();
                        if azure {
                            q.append_pair("comp", "list");
                            if let Some(m) = &next {
                                q.append_pair("marker", m);
                            }
                            q.append_pair("prefix", &under);
                            q.append_pair("restype", "container");
                        } else {
                            if let Some(m) = &next {
                                q.append_pair("continuation-token", m);
                            }
                            q.append_pair("list-type", "2");
                            q.append_pair("prefix", &under);
                        }
                    }
                    let text = self
                        .send(
                            reqwest::Method::GET,
                            url.as_str(),
                            Vec::new(),
                            None,
                            EMPTY_SHA256,
                        )
                        .await?
                        .text()
                        .await
                        .map_err(err)?;
                    let (each, size, name, more) = if azure {
                        ("Blob", "Content-Length", "Name", "NextMarker")
                    } else {
                        ("Contents", "Size", "Key", "NextContinuationToken")
                    };
                    let skip = if prefix.is_empty() {
                        0
                    } else {
                        prefix.len() + 1
                    };
                    for block in blocks(&text, each) {
                        if let Some(key) = tag(block, name) {
                            found.push(Object {
                                name: key.get(skip..).unwrap_or_default().to_owned(),
                                size: tag(block, size).and_then(|s| s.parse().ok()).unwrap_or(0),
                            });
                        }
                    }
                    next = tag(&text, more).filter(|m| !m.is_empty());
                    if next.is_none() {
                        break;
                    }
                }
            }
        }
        found.retain(|o| is_copy(&o.name));
        found.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(found)
    }

    /// Reads the copy `name` into the new file `to`.
    pub async fn get(&self, name: &str, to: &Path) -> Result<()> {
        if !is_copy(name) {
            return Err(Error(format!("{name} is not the name of a copy of neo")));
        }
        match &self.kind {
            Kind::Folder(dir) => tokio::fs::copy(dir.join(name), to)
                .await
                .map(drop)
                .map_err(|e| Error(format!("{name}: {e}"))),
            Kind::S3 { base, prefix } | Kind::Azure { base, prefix } => {
                let url = format!("{base}/{}", encode_path(&join(prefix, name)));
                let mut res = self
                    .send(reqwest::Method::GET, &url, Vec::new(), None, EMPTY_SHA256)
                    .await?;
                let mut options = tokio::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                options.mode(0o600);
                let mut f = options.open(to).await.map_err(err)?;
                while let Some(chunk) = res
                    .chunk()
                    .await
                    .map_err(|e| Error(format!("the copy is cut: {}", e.without_url())))?
                {
                    f.write_all(&chunk).await.map_err(err)?;
                }
                f.sync_all().await.map_err(err)
            }
        }
    }

    pub async fn delete(&self, name: &str) -> Result<()> {
        if !is_copy(name) {
            return Err(Error(format!("{name} is not the name of a copy of neo")));
        }
        match &self.kind {
            Kind::Folder(dir) => tokio::fs::remove_file(dir.join(name)).await.map_err(err),
            Kind::S3 { base, prefix } | Kind::Azure { base, prefix } => {
                let url = format!("{base}/{}", encode_path(&join(prefix, name)));
                self.send(
                    reqwest::Method::DELETE,
                    &url,
                    Vec::new(),
                    None,
                    EMPTY_SHA256,
                )
                .await
                .map(drop)
            }
        }
    }
}

/// `neo-<date>T<time>Z.tar.gz`, with `.enc` once encrypted.
pub fn is_copy(name: &str) -> bool {
    let stem = name.strip_suffix(".enc").unwrap_or(name);
    stem.strip_prefix("neo-")
        .and_then(|s| s.strip_suffix(".tar.gz"))
        .is_some_and(|t| {
            t.len() == 16
                && t.bytes()
                    .all(|b| b.is_ascii_digit() || b == b'T' || b == b'Z')
        })
}

const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

async fn file_sha256(path: &Path) -> Result<String> {
    let mut f = tokio::fs::File::open(path).await.map_err(err)?;
    let mut digest = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        match f.read(&mut buf).await.map_err(err)? {
            0 => return Ok(hex(&digest.finalize())),
            n => digest.update(&buf[..n]),
        }
    }
}

/// RFC 3986, as the signature wants it.
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn encode_path(path: &str) -> String {
    path.split('/').map(encode).collect::<Vec<_>>().join("/")
}

/// The `Authorization` of AWS signature version 4. `headers` are all signed, in alphabetical order.
#[allow(clippy::too_many_arguments)]
fn sign_v4(
    id: &str,
    secret: &str,
    region: &str,
    service: &str,
    method: &str,
    url: &url::Url,
    headers: &[(&str, String)],
    payload_sha256: &str,
    now: &str,
) -> Result<String> {
    let mac = |key: &[u8], data: &str| -> Result<Vec<u8>> {
        let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(err)?;
        m.update(data.as_bytes());
        Ok(m.finalize().into_bytes().to_vec())
    };
    let mut query: Vec<(String, String)> = url
        .query_pairs()
        .map(|(k, v)| (encode(&k), encode(&v)))
        .collect();
    query.sort();
    let query: Vec<String> = query.into_iter().map(|(k, v)| format!("{k}={v}")).collect();
    let canonical_headers: String = headers
        .iter()
        .map(|(n, v)| format!("{n}:{}\n", v.trim()))
        .collect();
    let signed = headers
        .iter()
        .map(|(n, _)| *n)
        .collect::<Vec<_>>()
        .join(";");
    let request = format!(
        "{method}\n{}\n{}\n{canonical_headers}\n{signed}\n{payload_sha256}",
        url.path(),
        query.join("&")
    );
    let date = &now[..8];
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{now}\n{scope}\n{}",
        hex(&Sha256::digest(request.as_bytes()))
    );
    let mut key = mac(format!("AWS4{secret}").as_bytes(), date)?;
    for part in [region, service, "aws4_request"] {
        key = mac(&key, part)?;
    }
    Ok(format!(
        "AWS4-HMAC-SHA256 Credential={id}/{scope}, SignedHeaders={signed}, Signature={}",
        hex(&mac(&key, &to_sign)?)
    ))
}

/// The contents of each `<name>…</name>` of an XML answer.
fn blocks<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    xml.split(&open)
        .skip(1)
        .filter_map(|s| s.split_once(&close).map(|(inside, _)| inside))
        .collect()
}

fn tag(xml: &str, name: &str) -> Option<String> {
    blocks(xml, name).first().map(|s| {
        s.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `get-vanilla` of the AWS signature test suite.
    #[test]
    fn the_signature_is_the_one_of_the_test_suite() {
        let url = url::Url::parse("https://example.amazonaws.com/").unwrap();
        let headers = [
            ("host", "example.amazonaws.com".to_owned()),
            ("x-amz-date", "20150830T123600Z".to_owned()),
        ];
        let got = sign_v4(
            "AKIDEXAMPLE",
            "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
            "us-east-1",
            "service",
            "GET",
            &url,
            &headers,
            EMPTY_SHA256,
            "20150830T123600Z",
        )
        .unwrap();
        assert!(
            got.ends_with(
                "Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
            ),
            "{got}"
        );
    }

    #[test]
    fn only_copies_of_neo_are_ever_touched() {
        assert!(is_copy("neo-20270101T020000Z.tar.gz"));
        assert!(is_copy("neo-20270101T020000Z.tar.gz.enc"));
        for other in [
            "neo-20270101T020000Z.tar.gz.part",
            "neo-x.tar.gz",
            "../neo-20270101T020000Z.tar.gz",
            "photos.zip",
        ] {
            assert!(!is_copy(other), "{other}");
        }
    }
}
