//! The full backups against a storage that speaks S3 and Azure Blob, kept in memory.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use neo_server::fullbackup::{self, Storage};
use neo_store::config::FullBackupSettings;

type Objects = Arc<Mutex<BTreeMap<String, Vec<u8>>>>;

async fn storage(
    State(objects): State<Objects>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Vec<u8>) {
    let query: BTreeMap<String, String> =
        url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
            .into_owned()
            .collect();
    // Signed (S3) or with a shared access signature (Azure): never anonymous.
    let signed = headers
        .get("authorization")
        .is_some_and(|a| a.as_bytes().starts_with(b"AWS4-HMAC-SHA256 "));
    if !signed && !query.contains_key("sig") {
        return (StatusCode::FORBIDDEN, b"<Code>AccessDenied</Code>".to_vec());
    }
    let mut objects = objects.lock().unwrap();
    let path = uri.path().trim_start_matches('/').to_owned();
    if method == Method::GET && (query.contains_key("list-type") || query.contains_key("comp")) {
        let azure = query.contains_key("comp");
        let under = format!("{path}/{}", query["prefix"]);
        let xml: String = objects
            .iter()
            .filter(|(k, _)| k.starts_with(&under))
            .map(|(k, v)| {
                let key = &k[path.len() + 1..];
                if azure {
                    format!(
                        "<Blob><Name>{key}</Name><Properties><Content-Length>{}</Content-Length></Properties></Blob>",
                        v.len()
                    )
                } else {
                    format!("<Contents><Key>{key}</Key><Size>{}</Size></Contents>", v.len())
                }
            })
            .collect();
        return (StatusCode::OK, xml.into_bytes());
    }
    match method {
        Method::PUT => {
            objects.insert(path, body.to_vec());
            (StatusCode::CREATED, Vec::new())
        }
        Method::GET => match objects.get(&path) {
            Some(b) => (StatusCode::OK, b.clone()),
            None => (StatusCode::NOT_FOUND, b"<Code>NoSuchKey</Code>".to_vec()),
        },
        Method::DELETE => {
            objects.remove(&path);
            (StatusCode::NO_CONTENT, Vec::new())
        }
        _ => (StatusCode::METHOD_NOT_ALLOWED, Vec::new()),
    }
}

async fn serve() -> (String, Objects) {
    let objects = Objects::default();
    let app = axum::Router::new()
        .fallback(storage)
        .layer(axum::extract::DefaultBodyLimit::disable())
        .with_state(objects.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, objects)
}

fn secrets(name: &str) -> Option<String> {
    match name {
        "AWS_ACCESS_KEY_ID" => Some("id".into()),
        "AWS_SECRET_ACCESS_KEY" => Some("secret".into()),
        "AZURE_STORAGE_SAS_TOKEN" => Some("sv=2021&sig=abc".into()),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_goes_through_each_storage_and_comes_back() {
    let (url, objects) = serve().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, b"the archive").unwrap();
    for to in ["s3://bucket/some/prefix", "azure://account/container/neo"] {
        let cfg = FullBackupSettings {
            to: Some(to.into()),
            endpoint: Some(url.clone()),
            ..FullBackupSettings::default()
        };
        let storage = Storage::open(&cfg, &secrets).unwrap();
        let name = "neo-20270101T020000Z.tar.gz.enc";
        storage.put(name, &file).await.unwrap();
        let found = storage.list().await.unwrap();
        assert_eq!(found.len(), 1, "{to}: {found:?}");
        assert_eq!((found[0].name.as_str(), found[0].size), (name, 11));
        let back = dir.path().join("back");
        storage.get(name, &back).await.unwrap();
        assert_eq!(std::fs::read(&back).unwrap(), b"the archive");
        std::fs::remove_file(&back).unwrap();
        storage.delete(name).await.unwrap();
        assert!(storage.list().await.unwrap().is_empty());
        let gone = storage.get(name, &back).await.unwrap_err();
        assert!(gone.0.contains("NoSuchKey"), "{gone}");
    }
    assert!(objects.lock().unwrap().is_empty());
}

/// The recovery case: the server is gone, only the storage and the key remain.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_server_is_taken_back_from_the_storage() {
    let (url, _objects) = serve().await;
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("config.yaml"), "{}\n").unwrap();
    std::fs::write(
        home.path().join(".env"),
        "AWS_ACCESS_KEY_ID=id\nAWS_SECRET_ACCESS_KEY=secret\nK=0123456789abcdef0123456789abcdef\n",
    )
    .unwrap();
    let cfg = FullBackupSettings {
        to: Some("s3://bucket".into()),
        endpoint: Some(url),
        key_env: Some("K".into()),
        ..FullBackupSettings::default()
    };
    let copy = fullbackup::run(home.path(), &cfg).await.unwrap();
    assert!(fullbackup::State::read(home.path()).verified_ms.is_some());

    let elsewhere = tempfile::tempdir().unwrap();
    let storage = Storage::open(&cfg, &secrets).unwrap();
    let key = "0123456789abcdef0123456789abcdef";
    let clear = fullbackup::fetch(&storage, &copy.name, Some(key), elsewhere.path())
        .await
        .unwrap();
    let mut said = Vec::new();
    fullbackup::check(&clear, &mut |_, t| said.push(t.to_owned()))
        .await
        .unwrap();
    assert!(said.iter().any(|t| t.contains("config.yaml")), "{said:?}");
}
