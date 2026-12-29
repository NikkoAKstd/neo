//! Two authorities and a fake daemon, for the tests of the link between pods.
#![allow(dead_code)]

use std::path::Path;

use neo_tools::wire::{encode, Request, Response};
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

pub type Authority = CertifiedIssuer<'static, KeyPair>;

pub fn authority() -> Authority {
    let mut p = CertificateParams::new(Vec::<String>::new()).unwrap();
    p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    CertifiedIssuer::self_signed(p, KeyPair::generate().unwrap()).unwrap()
}

/// The folder of one end: its certificate for `name`, signed by `own`, and the authority of the other end.
pub fn end(dir: &Path, name: &str, own: &Authority, other: &Authority) {
    std::fs::create_dir_all(dir).unwrap();
    let key = KeyPair::generate().unwrap();
    let cert = CertificateParams::new(vec![name.to_owned()])
        .unwrap()
        .signed_by(&key, own)
        .unwrap();
    std::fs::write(dir.join("tls.crt"), cert.pem()).unwrap();
    std::fs::write(dir.join("tls.key"), key.serialize_pem()).unwrap();
    std::fs::write(dir.join("ca.crt"), other.pem()).unwrap();
}

/// A daemon that answers a call with `<tag>:<workspace>`.
pub fn daemon(path: &Path, tag: &'static str) {
    let listener = UnixListener::bind(path).unwrap();
    tokio::spawn(async move {
        loop {
            let (s, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let (r, mut w) = s.into_split();
                let mut lines = BufReader::new(r).split(b'\n');
                while let Ok(Some(line)) = lines.next_segment().await {
                    let answer = match Request::parse(&line) {
                        Ok(Request::Ping {}) => Response::Pong,
                        Ok(Request::Exec {
                            call_id,
                            session_id,
                            ..
                        }) => Response::Result {
                            call_id,
                            ok: true,
                            content: format!("{tag}:{session_id}"),
                            truncated: false,
                        },
                        _ => continue,
                    };
                    if w.write_all(&encode(&answer).unwrap()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
}
