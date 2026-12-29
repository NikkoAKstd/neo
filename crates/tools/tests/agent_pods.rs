//! A pod of tools per sub-agent (`neo_tools::agent_pods`), against a fake cluster and a real link.
#![cfg(unix)]

mod pods;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_tools::agent_pods::{request, Cluster, Owner, Service, Settings};
use neo_tools::client::{as_agent, ClientCaps, ToolClient};
use neo_tools::link;
use neo_tools::wire::Limits;
use pods::{authority, daemon, end};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// What the cluster was asked, and how it behaves.
#[derive(Default)]
struct Fake {
    created: Vec<Value>,
    deleted: Vec<String>,
    refuse: bool,
    never_ready: bool,
}

type Shared = Arc<Mutex<Fake>>;

/// `METHOD PATH`, body -> status, answer.
fn api(fake: &Shared, line: &str, body: &[u8]) -> (u16, Value) {
    let mut f = fake.lock().unwrap();
    let mut words = line.split(' ');
    let (method, path) = (words.next().unwrap(), words.next().unwrap());
    let rest = path.strip_prefix("/api/v1/namespaces/neo/pods").unwrap();
    match method {
        "POST" if f.refuse => (403, json!({"message": "pods is forbidden"})),
        "POST" => {
            f.created.push(serde_json::from_slice(body).unwrap());
            (201, json!({}))
        }
        "GET" if rest.starts_with("?labelSelector=neo/owner%3Duid-1") => (
            200,
            json!({"items": [{"metadata": {"name": "neo-agent-old"}}]}),
        ),
        "GET" if f.never_ready => (
            200,
            json!({"status": {"phase": "Pending", "conditions": [
                {"type": "PodScheduled", "status": "False", "message": "Insufficient memory"}]}}),
        ),
        "GET" => (
            200,
            json!({"status": {"phase": "Running", "podIP": "127.0.0.1",
                "conditions": [{"type": "Ready", "status": "True"}]}}),
        ),
        "DELETE" => {
            let name = rest[1..].split('?').next().unwrap().to_owned();
            f.deleted.push(name);
            (200, json!({}))
        }
        _ => (405, Value::Null),
    }
}

async fn cluster(fake: Shared) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            let fake = fake.clone();
            tokio::spawn(async move {
                let (r, mut w) = s.split();
                let mut r = BufReader::new(r);
                let (mut first, mut length, mut token) = (String::new(), 0, false);
                r.read_line(&mut first).await.unwrap();
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).await.unwrap();
                    let h = h.trim().to_ascii_lowercase();
                    if h.is_empty() {
                        break;
                    }
                    if let Some(n) = h.strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                    token |= h == "authorization: bearer t0ken";
                }
                assert!(token, "the account's token");
                let mut body = vec![0; length];
                r.read_exact(&mut body).await.unwrap();
                let (status, v) = api(&fake, &first, &body);
                let v = v.to_string();
                let _ = w
                    .write_all(
                        format!(
                            "HTTP/1.1 {status} x\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{v}",
                            v.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            });
        }
    });
    base
}

struct Bench {
    dir: tempfile::TempDir,
    fake: Shared,
    service: Arc<Service>,
    stop: CancellationToken,
}

impl Bench {
    /// `max` pods at once; the sub-agents' pods are all one real daemon behind a real link.
    async fn new(max: usize) -> Bench {
        let dir = tempfile::tempdir().unwrap();
        let at = |n: &str| dir.path().join(n);
        let (tools, core) = (authority(), authority());
        end(&at("tools"), link::TOOLS_NAME, &tools, &core);
        end(&at("core"), "neo-core", &core, &tools);
        daemon(&at("main.sock"), "main");
        daemon(&at("pod.sock"), "pod");
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = tcp.local_addr().unwrap().port();
        tokio::spawn(link::serve(
            tcp,
            at("pod.sock"),
            link::server_config(&at("tools")).unwrap(),
        ));
        std::fs::create_dir(at("account")).unwrap();
        std::fs::write(at("account/token"), "t0ken\n").unwrap();
        std::fs::write(at("account/namespace"), "neo").unwrap();
        std::fs::write(at("account/ca.crt"), core.pem()).unwrap();
        std::fs::create_dir(at("templates")).unwrap();
        std::fs::write(at("templates/default.json"), TEMPLATE).unwrap();
        let fake = Shared::default();
        let base = cluster(fake.clone()).await;
        let service = Arc::new(Service::new(
            Cluster::new(&base, &at("account")).unwrap(),
            Settings {
                sockets: dir.path().into(),
                templates: at("templates"),
                owner: Owner {
                    name: "neo-0".into(),
                    uid: "uid-1".into(),
                },
                max,
                wait: Duration::from_millis(300),
                start_timeout: Duration::from_secs(2),
                port,
            },
            link::client_config(&at("core")).unwrap(),
        ));
        let stop = CancellationToken::new();
        let listener = link::bind(&at("service.sock")).unwrap();
        tokio::spawn(service.clone().serve(listener, stop.clone()));
        Bench {
            dir,
            fake,
            service,
            stop,
        }
    }
    fn socket(&self) -> PathBuf {
        self.dir.path().join("service.sock")
    }
    fn client(&self) -> ToolClient {
        ToolClient::connect(self.dir.path().join("main.sock"), ClientCaps::default())
            .with_agent_pods(self.socket())
    }
    async fn deleted(&self, n: usize) -> Vec<String> {
        for _ in 0..100 {
            let d = self.fake.lock().unwrap().deleted.clone();
            if d.len() >= n {
                return d;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{n} pods should have been removed");
    }
    fn created(&self) -> Vec<Value> {
        self.fake.lock().unwrap().created.clone()
    }
}

const TEMPLATE: &str = r#"{"apiVersion":"v1","kind":"Pod","metadata":{"labels":{"app":"neo-agent"}},"spec":{"containers":[{"image":"ours"}]}}"#;

async fn call(c: &ToolClient) -> Result<String, String> {
    let (tx, _rx) = mpsc::channel(1);
    let limits = Limits {
        timeout_s: 5,
        max_output: 1000,
    };
    c.exec("chat", "1", "shell_exec", json!({}), limits, tx)
        .await
        .map(|o| o.content)
        .map_err(|e| e.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sub_agent_has_its_pod_for_as_long_as_it_lives() {
    let b = Bench::new(2).await;
    let c = b.client();
    assert_eq!(call(&c).await.unwrap(), "main:chat");
    let agent = c.new_agent();
    assert!(agent.is_some());
    assert!(b.created().is_empty(), "no pod before the first tool call");
    as_agent(agent.clone(), async {
        assert_eq!(call(&c).await.unwrap(), "pod:chat");
        assert_eq!(call(&c).await.unwrap(), "pod:chat");
    })
    .await;
    // The conversation itself keeps the main daemon.
    assert_eq!(call(&c).await.unwrap(), "main:chat");
    let made = b.created();
    assert_eq!(made.len(), 1, "one pod for all its calls");
    // The template, with a name and an owner: nothing else.
    let name = made[0]["metadata"]["name"].as_str().unwrap().to_owned();
    let mut expected: Value = serde_json::from_str(TEMPLATE).unwrap();
    expected["metadata"]["name"] = json!(name);
    expected["metadata"]["labels"]["neo/owner"] = json!("uid-1");
    expected["metadata"]["ownerReferences"] =
        json!([{"apiVersion": "v1", "kind": "Pod", "name": "neo-0", "uid": "uid-1"}]);
    assert_eq!(made[0], expected);
    assert!(b.fake.lock().unwrap().deleted.is_empty());
    drop(agent);
    assert_eq!(b.deleted(1).await, std::slice::from_ref(&name));
    assert!(!b.dir.path().join(format!("{name}.sock")).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_service_sub_agents_share_the_daemon() {
    let b = Bench::new(1).await;
    let c = ToolClient::connect(b.dir.path().join("main.sock"), ClientCaps::default());
    assert!(c.new_agent().is_none());
    let said = as_agent(c.new_agent(), call(&c)).await;
    assert_eq!(said.unwrap(), "main:chat");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_too_many_waits_for_a_place_then_is_refused() {
    let b = Bench::new(1).await;
    let first = request(&b.socket(), "default").await.unwrap();
    let why = request(&b.socket(), "default").await.err().unwrap();
    assert!(why.contains("tools.agents.max"), "{why}");
    assert_eq!(b.created().len(), 1);
    let socket = b.socket();
    let next = tokio::spawn(async move { request(&socket, "default").await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(first);
    assert!(
        next.await.unwrap().is_ok(),
        "the place of the one that left"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pod_that_cannot_start_says_why_and_is_removed() {
    let b = Bench::new(2).await;
    let c = b.client();
    b.fake.lock().unwrap().never_ready = true;
    let why = as_agent(c.new_agent(), call(&c)).await.unwrap_err();
    assert!(why.contains("Insufficient memory"), "{why}");
    b.deleted(1).await;
    b.fake.lock().unwrap().refuse = true;
    let why = as_agent(c.new_agent(), call(&c)).await.unwrap_err();
    assert!(why.contains("pods is forbidden"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_profile_the_chart_did_not_prepare_makes_nothing() {
    let b = Bench::new(2).await;
    let why = request(&b.socket(), "other").await.err().unwrap();
    assert!(why.contains("tools.profiles"), "{why}");
    assert!(request(&b.socket(), "../templates/default").await.is_err());
    assert!(b.created().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn whoever_leaves_while_it_starts_leaves_no_pod() {
    let b = Bench::new(2).await;
    b.fake.lock().unwrap().never_ready = true;
    let socket = b.socket();
    let asking = tokio::spawn(async move { request(&socket, "default").await.is_ok() });
    while b.created().is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    asking.abort();
    b.deleted(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_service_removes_its_pods_when_it_stops_and_those_of_a_previous_run() {
    let b = Bench::new(2).await;
    assert_eq!(b.service.sweep().await, Ok(1));
    assert_eq!(b.deleted(1).await, ["neo-agent-old"]);
    let _pod = request(&b.socket(), "default").await.unwrap();
    b.stop.cancel();
    b.deleted(2).await;
}
