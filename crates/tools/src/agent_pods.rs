//! A pod of tools for each sub-agent (`tools.mode: agents` of the Helm chart): the small service, in the server's
//! pod but in a container of its own, that alone may create pods.
//!
//! What a requester (the server, or whoever took it over) chooses: the PROFILE, among those the chart prepared. Not
//! the image, nor a command, an option, a volume, a name. The pod comes from a template file the chart wrote.
//!
//! One connection = one pod: the request is a line, the answer is the path of the socket that leads to the pod, and
//! the pod lives as long as the connection. A server that stops or crashes leaves nothing behind; if it is this
//! service that disappears, the pods of its own pod are removed at its next start, or by the cluster (their owner).
//!
//! Threat model: `docs/fr/contributing/security/threat-model-tools-pods.md`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rustls::ClientConfig;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

const MAX_REQUEST_BYTES: u64 = 256;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// A node may have to pull the image first.
pub const START_TIMEOUT: Duration = Duration::from_secs(180);
/// How long a sub-agent waits for another one's place.
pub const PLACE_TIMEOUT: Duration = Duration::from_secs(300);
const POLL: Duration = Duration::from_millis(300);
const API_TIMEOUT: Duration = Duration::from_secs(15);
/// The pod's port, where `neo-link serve` listens.
pub const PORT: u16 = 7443;
/// The label that names the pod of the server a sub-agent's pod belongs to.
const OWNER_LABEL: &str = "neo/owner";

/// The API of the cluster, for the pods of one namespace.
pub struct Cluster {
    http: reqwest::Client,
    pods: String,
    /// Read again at each request: the cluster renews it.
    token: PathBuf,
}

impl Cluster {
    /// `base`: `https://host:port`; `account`: the folder with `token`, `ca.crt` and `namespace`.
    pub fn new(base: &str, account: &Path) -> Result<Cluster, String> {
        let read = |name: &str| {
            std::fs::read(account.join(name)).map_err(|e| format!("{name} of the account: {e}"))
        };
        let namespace = String::from_utf8_lossy(&read("namespace")?)
            .trim()
            .to_owned();
        let ca = reqwest::Certificate::from_pem(&read("ca.crt")?)
            .map_err(|_| "ca.crt of the account: unreadable".to_owned())?;
        let http = neo_core::outbound::client_builder()
            .add_root_certificate(ca)
            .tls_built_in_root_certs(false)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(API_TIMEOUT)
            .no_proxy()
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Cluster {
            http,
            pods: format!("{base}/api/v1/namespaces/{namespace}/pods"),
            token: account.join("token"),
        })
    }

    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, String> {
        let token = std::fs::read_to_string(&self.token).map_err(|e| format!("token: {e}"))?;
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.pods))
            .bearer_auth(token.trim());
        if let Some(b) = body {
            request = request
                .header("content-type", "application/json")
                .body(b.to_string());
        }
        let answer = request
            .send()
            .await
            .map_err(|e| format!("the cluster does not answer: {}", e.without_url()))?;
        let status = answer.status();
        let value: Value = answer
            .bytes()
            .await
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(value);
        }
        Err(format!(
            "the cluster refused ({}): {}",
            status.as_u16(),
            short(value["message"].as_str().unwrap_or("no reason given"))
        ))
    }

    async fn delete(&self, name: &str) -> Result<(), String> {
        self.call(
            reqwest::Method::DELETE,
            &format!("/{name}?gracePeriodSeconds=5"),
            None,
        )
        .await
        .map(drop)
    }
}

fn short(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(300).collect()
}

/// The pod of the server this service runs in: its pods belong to it.
#[derive(Clone)]
pub struct Owner {
    pub name: String,
    pub uid: String,
}

pub struct Settings {
    /// Where the sockets that lead to the pods are made.
    pub sockets: PathBuf,
    /// `<profile>.json`: the pod of a sub-agent of that profile.
    pub templates: PathBuf,
    pub owner: Owner,
    /// Pods at once.
    pub max: usize,
    /// How long a request waits for a place.
    pub wait: Duration,
    pub start_timeout: Duration,
    /// Other than [`PORT`] in the tests only.
    pub port: u16,
}

pub struct Service {
    cluster: Cluster,
    settings: Settings,
    tls: Arc<ClientConfig>,
    slots: Arc<Semaphore>,
}

/// The request: an object with EXACTLY the key `profile`.
pub fn parse_request(line: &[u8]) -> Result<String, &'static str> {
    let v: Value = serde_json::from_slice(line).map_err(|_| "bad_request")?;
    let o = v
        .as_object()
        .filter(|o| o.len() == 1)
        .ok_or("bad_request")?;
    let name = o
        .get("profile")
        .and_then(Value::as_str)
        .ok_or("bad_request")?;
    if name != "default" && !crate::provision::valid_name(name) {
        return Err("invalid_name");
    }
    Ok(name.to_owned())
}

/// Why a pod is not ready yet, in the cluster's words.
fn waiting_for(pod: &Value) -> String {
    let status = &pod["status"];
    let each = |list: &str| {
        status[list]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|c| c["state"]["waiting"]["reason"].as_str())
            .map(str::to_owned)
    };
    each("containerStatuses")
        .or_else(|| {
            status["conditions"].as_array()?.iter().find_map(|c| {
                (c["status"] == "False")
                    .then(|| c["message"].as_str())
                    .flatten()
                    .map(short)
            })
        })
        .unwrap_or_else(|| "it is still starting".to_owned())
}

/// The address of a pod all of whose containers are ready.
fn ready_at(pod: &Value) -> Option<String> {
    let ready = pod["status"]["conditions"]
        .as_array()?
        .iter()
        .any(|c| c["type"] == "Ready" && c["status"] == "True");
    let ip: std::net::IpAddr = pod["status"]["podIP"].as_str()?.parse().ok()?;
    ready.then(|| ip.to_string())
}

fn random_name() -> Result<String, String> {
    use std::io::Read;
    let mut b = [0u8; 8];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "neo-agent-{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    ))
}

impl Service {
    pub fn new(cluster: Cluster, settings: Settings, tls: Arc<ClientConfig>) -> Service {
        let slots = Arc::new(Semaphore::new(settings.max));
        Service {
            cluster,
            settings,
            tls,
            slots,
        }
    }

    /// Removes the pods a previous run of this service left (this container restarted, not its pod).
    pub async fn sweep(&self) -> Result<usize, String> {
        let list = self
            .cluster
            .call(
                reqwest::Method::GET,
                &format!("?labelSelector={OWNER_LABEL}%3D{}", self.settings.owner.uid),
                None,
            )
            .await?;
        let mut n = 0;
        for pod in list["items"].as_array().into_iter().flatten() {
            if let Some(name) = pod["metadata"]["name"].as_str() {
                self.cluster.delete(name).await?;
                n += 1;
            }
        }
        Ok(n)
    }

    /// Serves until `stop`, then removes the pods still there.
    pub async fn serve(self: Arc<Self>, listener: UnixListener, stop: CancellationToken) {
        let tasks = tokio_util::task::TaskTracker::new();
        loop {
            let stream = tokio::select! {
                () = stop.cancelled() => break,
                got = listener.accept() => match got {
                    Ok((s, _)) => s,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                },
            };
            if !crate::link::same_uid(&stream) {
                continue;
            }
            let (service, stop) = (self.clone(), stop.clone());
            tasks.spawn(async move { service.handle(stream, stop).await });
        }
        tasks.close();
        tasks.wait().await;
    }

    async fn handle(&self, stream: UnixStream, stop: CancellationToken) {
        let (r, mut w) = stream.into_split();
        let mut r = BufReader::new(r);
        let mut line = Vec::new();
        let mut first = (&mut r).take(MAX_REQUEST_BYTES);
        let read = first.read_until(b'\n', &mut line);
        if !matches!(tokio::time::timeout(REQUEST_TIMEOUT, read).await, Ok(Ok(n)) if n > 0) {
            return;
        }
        let refusal = |code: &str, why: &str| json!({"ok": false, "error": code, "detail": why});
        let answer = |v: Value| format!("{v}\n").into_bytes();
        let profile = match parse_request(&line) {
            Ok(p) => p,
            Err(code) => {
                let _ = w.write_all(&answer(refusal(code, ""))).await;
                return;
            }
        };
        // Whoever asked is gone: nothing more is ever sent on this connection.
        let mut byte = [0u8; 1];
        let gone = async {
            tokio::select! {
                _ = r.read(&mut byte) => {}
                () = stop.cancelled() => {}
            }
        };
        tokio::pin!(gone);
        // All the places taken: wait for a sub-agent to finish, a group of them may be larger than the limit.
        let _slot = tokio::select! {
            got = tokio::time::timeout(self.settings.wait, self.slots.clone().acquire_owned()) => match got {
                Ok(Ok(slot)) => slot,
                _ => {
                    let _ = w.write_all(&answer(refusal("limit_reached", ""))).await;
                    return;
                }
            },
            () = &mut gone => return,
        };
        let name = match random_name() {
            Ok(n) => n,
            Err(e) => {
                let _ = w.write_all(&answer(refusal("failed", &e))).await;
                return;
            }
        };
        // The creation is never abandoned halfway: a request already on its way would make a pod nobody removes.
        let started = match self.create(&name, &profile).await {
            Err(why) => Some(Err(why)),
            Ok(()) => tokio::select! {
                got = self.wait_ready(&name) => Some(got),
                () = &mut gone => None,
            },
        };
        let socket = self.settings.sockets.join(format!("{name}.sock"));
        match started {
            Some(Ok(address)) => match crate::link::bind(&socket) {
                Ok(listener) => {
                    let _ = w
                        .write_all(&answer(json!({"ok": true, "socket": &socket})))
                        .await;
                    tokio::select! {
                        () = crate::link::forward(listener, address, self.tls.clone()) => {}
                        () = &mut gone => {}
                    }
                }
                Err(e) => {
                    let _ = w
                        .write_all(&answer(refusal("failed", &e.to_string())))
                        .await;
                }
            },
            Some(Err(why)) => {
                eprintln!("neo-link: the pod of a sub-agent ({profile}) did not start: {why}");
                let _ = w.write_all(&answer(refusal("failed", &why))).await;
            }
            None => {}
        }
        let _ = std::fs::remove_file(&socket);
        // Also after a creation that failed: a cluster that did not answer in time may have made it.
        self.remove(&name).await;
    }

    /// Removes a pod, insisting a little: one that stays keeps its memory.
    async fn remove(&self, name: &str) {
        for wait in [1, 3, 0] {
            match self.cluster.delete(name).await {
                Ok(()) => return,
                Err(e) if e.contains("(404)") => return,
                Err(e) if wait == 0 => eprintln!("neo-link: {name} is not removed: {e}"),
                Err(_) => tokio::time::sleep(Duration::from_secs(wait)).await,
            }
        }
    }

    async fn create(&self, name: &str, profile: &str) -> Result<(), String> {
        let file = self.settings.templates.join(format!("{profile}.json"));
        let text = std::fs::read(&file).map_err(|_| {
            format!("no pod is prepared for the profile {profile} (tools.profiles of the chart)")
        })?;
        let mut pod: Value =
            serde_json::from_slice(&text).map_err(|_| "unreadable pod template".to_owned())?;
        let owner = &self.settings.owner;
        pod["metadata"]["name"] = json!(name);
        pod["metadata"]["labels"][OWNER_LABEL] = json!(owner.uid);
        pod["metadata"]["ownerReferences"] = json!([{
            "apiVersion": "v1", "kind": "Pod", "name": owner.name, "uid": owner.uid,
        }]);
        self.cluster
            .call(reqwest::Method::POST, "", Some(&pod))
            .await
            .map(drop)
    }

    /// Waits until the daemon of the pod answers; its address.
    async fn wait_ready(&self, name: &str) -> Result<String, String> {
        let deadline = tokio::time::Instant::now() + self.settings.start_timeout;
        let mut why = "it is still starting".to_owned();
        while tokio::time::Instant::now() < deadline {
            let pod = self
                .cluster
                .call(reqwest::Method::GET, &format!("/{name}"), None)
                .await?;
            if matches!(
                pod["status"]["phase"].as_str(),
                Some("Failed" | "Succeeded")
            ) {
                return Err(format!(
                    "the pod stopped at once: {}",
                    short(
                        pod["status"]["message"]
                            .as_str()
                            .unwrap_or("no reason given")
                    )
                ));
            }
            if let Some(ip) = ready_at(&pod) {
                let address = match ip.contains(':') {
                    true => format!("[{ip}]:{}", self.settings.port),
                    false => format!("{ip}:{}", self.settings.port),
                };
                if crate::link::answers(&address, &self.tls).await {
                    return Ok(address);
                }
                why = "its daemon does not answer yet".to_owned();
            } else {
                why = waiting_for(&pod);
            }
            tokio::time::sleep(POLL).await;
        }
        Err(format!(
            "the pod is not ready after {} s: {why}",
            self.settings.start_timeout.as_secs()
        ))
    }
}

// ------------------------------------------------------------------ server's side

/// A pod asked for one sub-agent. Dropping it removes the pod.
pub struct AgentPod {
    pub socket: PathBuf,
    _alive: UnixStream,
}

/// Asks `service` for a pod of tools for a sub-agent of `profile`.
pub async fn request(service: &Path, profile: &str) -> Result<AgentPod, String> {
    let work = async {
        let mut s = UnixStream::connect(service)
            .await
            .map_err(|_| "the service that creates the pods is not reachable".to_owned())?;
        s.write_all(format!("{}\n", json!({"profile": profile})).as_bytes())
            .await
            .map_err(|_| "the service that creates the pods hung up".to_owned())?;
        let mut line = Vec::new();
        let _ = BufReader::new(&mut s)
            .take(4096)
            .read_until(b'\n', &mut line)
            .await;
        let v: Value = serde_json::from_slice(&line)
            .map_err(|_| "no answer from the service that creates the pods".to_owned())?;
        if v["ok"] == json!(true) {
            let socket = v["socket"].as_str().ok_or("unreadable answer")?.into();
            return Ok(AgentPod { socket, _alive: s });
        }
        let detail = v["detail"].as_str().unwrap_or("");
        Err(match v["error"].as_str().unwrap_or("") {
            "limit_reached" => {
                "all the pods allowed for sub-agents are in use (tools.agents.max of the chart): \
                 try again when one has finished"
                    .to_owned()
            }
            "invalid_name" => format!("the profile {profile} cannot have a pod"),
            _ => format!("its pod could not start: {detail}"),
        })
    };
    tokio::time::timeout(
        PLACE_TIMEOUT + START_TIMEOUT + Duration::from_secs(60),
        work,
    )
    .await
    .map_err(|_| "the service that creates the pods did not answer in time".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_a_profile_and_nothing_else() {
        assert_eq!(
            parse_request(br#"{"profile":"default"}"#),
            Ok("default".into())
        );
        assert_eq!(parse_request(br#"{"profile":"dev"}"#), Ok("dev".into()));
        for bad in [
            &br#"{"profile":"dev","image":"evil"}"#[..],
            br#"{"image":"evil"}"#,
            br#"["dev"]"#,
            br#"{"profile":1}"#,
            b"",
        ] {
            assert_eq!(parse_request(bad), Err("bad_request"));
        }
        for bad in ["../default", "a/b", "", "Dev"] {
            let line = json!({"profile": bad}).to_string();
            assert_eq!(
                parse_request(line.as_bytes()),
                Err("invalid_name"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_pod_is_reached_once_ready_and_says_what_it_waits_for() {
        let pod = |ready: &str, ip: &str| {
            json!({"status": {"podIP": ip, "conditions": [
                {"type": "PodScheduled", "status": "True"}, {"type": "Ready", "status": ready}]}})
        };
        assert_eq!(
            ready_at(&pod("True", "10.42.0.7")).as_deref(),
            Some("10.42.0.7")
        );
        assert_eq!(ready_at(&pod("False", "10.42.0.7")), None);
        assert_eq!(ready_at(&pod("True", "evil.example.com")), None);
        assert_eq!(ready_at(&json!({"status": {}})), None);
        let stuck = json!({"status": {"conditions": [
            {"type": "PodScheduled", "status": "False", "message": "0/1 nodes are available: Insufficient memory."}]}});
        assert!(waiting_for(&stuck).contains("Insufficient memory"));
        let pull = json!({"status": {"containerStatuses": [{"state": {"waiting": {"reason": "ImagePullBackOff"}}}]}});
        assert_eq!(waiting_for(&pull), "ImagePullBackOff");
    }
}
