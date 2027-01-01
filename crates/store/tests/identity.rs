//! `neo_identity=azure` in the PostgreSQL URL: the password is a token of the pod's identity, asked
//! for again when it expires (needs `NEO_TEST_POSTGRES_URL`, a server that wants a password).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use neo_store::Store;

/// The token endpoint of the identity provider: answers `token` (its `expires_in` is one second, so
/// that the next connection asks again), and keeps what it was sent.
fn endpoint(token: Arc<Mutex<String>>) -> (String, Arc<AtomicUsize>, Arc<Mutex<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(AtomicUsize::new(0));
    let sent = Arc::new(Mutex::new(String::new()));
    let (count, last) = (asked.clone(), sent.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut buf = [0u8; 8192];
            let mut got = String::new();
            while !got.contains("client_assertion=") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                got.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            count.fetch_add(1, Ordering::SeqCst);
            *last.lock().unwrap() = got;
            let body = format!(
                r#"{{"access_token":"{}","token_type":"Bearer","expires_in":1}}"#,
                token.lock().unwrap()
            );
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, asked, sent)
}

#[test]
fn the_password_is_a_token_of_the_pod_asked_for_again_when_it_expires() {
    let Ok(url) = std::env::var("NEO_TEST_POSTGRES_URL") else {
        return;
    };
    let mut url = url::Url::parse(&url).unwrap();
    let Some(password) = url.password().map(str::to_owned) else {
        return;
    };
    url.set_password(None).unwrap();
    url.query_pairs_mut().append_pair("neo_identity", "azure");

    let token = Arc::new(Mutex::new(password.clone()));
    let (authority, asked, sent) = endpoint(token.clone());
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), "the-projected-token\n").unwrap();
    std::env::set_var("AZURE_CLIENT_ID", "pod-client");
    std::env::set_var("AZURE_TENANT_ID", "tenant");
    std::env::set_var("AZURE_FEDERATED_TOKEN_FILE", file.path());
    std::env::set_var("AZURE_AUTHORITY_HOST", &authority);

    let schema = format!("identity_{}", std::process::id());
    let open = || Store::open_postgres_in(url.as_str(), Some(&schema));
    open().unwrap();
    let first = asked.load(Ordering::SeqCst);
    assert!(first >= 1);
    {
        let sent = sent.lock().unwrap();
        assert!(sent.contains("/tenant/oauth2/v2.0/token"), "{sent}");
        assert!(sent.contains("client_id=pod-client"), "{sent}");
        assert!(
            sent.contains("client_assertion=the-projected-token"),
            "{sent}"
        );
        assert!(sent.contains("ossrdbms-aad.database.windows.net"), "{sent}");
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    open().unwrap();
    assert!(
        asked.load(Ordering::SeqCst) > first,
        "a new token once expired"
    );

    // Refused: the error says which identity, never the token.
    *token.lock().unwrap() = "not-the-password-9f2c".into();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let e = open().err().expect("refused").to_string();
    assert!(e.contains("pod-client"), "{e}");
    assert!(!e.contains("9f2c"), "{e}");

    std::env::remove_var("AZURE_TENANT_ID");
    let e = open().err().expect("refused").to_string();
    assert!(e.contains("AZURE_TENANT_ID"), "{e}");
}
