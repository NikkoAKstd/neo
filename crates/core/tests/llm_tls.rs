//! The certificate authorities of the machine count, next to those built into the binary: a company
//! proxy or the proxy of Docker Sandboxes ends TLS with its own, which only the system knows.
//! One test in this file: it sets `SSL_CERT_FILE` for its whole process.

use std::sync::Arc;
use std::time::Duration;

use neo_core::llm::{ChatMessage, ChatRequest, LlmClient, LlmConfig, LlmError};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// An authority (PEM) and a server for `localhost` signed by it, that answers 401 to everything.
async fn server() -> (String, u16) {
    let ca_key = KeyPair::generate().unwrap();
    let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_pem = ca.self_signed(&ca_key).unwrap().pem();
    let issuer = Issuer::new(ca, ca_key);
    let key = KeyPair::generate().unwrap();
    let cert = CertificateParams::new(vec!["localhost".to_string()])
        .unwrap()
        .signed_by(&key, &issuer)
        .unwrap();
    #[expect(deprecated, reason = "ring like the rest of neo")]
    let provider = rustls::crypto::ring::default_provider();
    let config = rustls::ServerConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der())),
        )
        .unwrap();
    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let socket = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = socket.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = socket.accept().await {
            let Ok(mut s) = tls.accept(tcp).await else {
                continue;
            };
            let mut buf = [0u8; 8192];
            let _ = s.read(&mut buf).await;
            let _ = s
                .write_all(
                    b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await;
            let _ = s.shutdown().await;
        }
    });
    (ca_pem, port)
}

async fn ask(port: u16) -> LlmError {
    let client = LlmClient::new(LlmConfig {
        base_url: format!("https://localhost:{port}/v1"),
        api_key: Some("k".into()),
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    });
    let req = ChatRequest {
        messages: vec![ChatMessage {
            role: "user".into(),
            content: "hi".into(),
            tool_calls: None,
            tool_call_id: None,
        }],
        model: "m".into(),
        ..Default::default()
    };
    match client.stream(req).await {
        Ok(_) => panic!("the server refuses every key"),
        Err(e) => e,
    }
}

#[tokio::test]
async fn an_authority_of_the_system_is_trusted_and_an_unknown_one_is_not() {
    let (ca, port) = server().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ca.pem");

    std::fs::write(&file, "").unwrap();
    std::env::set_var("SSL_CERT_FILE", &file);
    let e = ask(port).await;
    assert!(!matches!(e, LlmError::Status { .. }), "{e:?}");

    std::fs::write(&file, ca).unwrap();
    let e = ask(port).await;
    assert!(matches!(e, LlmError::Status { code: 401, .. }), "{e:?}");
}
