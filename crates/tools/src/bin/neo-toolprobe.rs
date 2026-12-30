//! Test client of the tool daemon, for `scripts/verify-isolation.sh`.
//!
//! It sends ONE call through the same proxy tool and client the server uses,
//! so a command reaches `shell_exec` by the real path (socket, daemon, call
//! cgroup, shell). It must run as the server's user: the socket is the
//! server's (`SocketUser=neo`, mode 0600).
//!
//! Usage:
//!   neo-toolprobe --socket PATH --session ID --command CMD [--timeout S]
//!   neo-toolprobe --socket PATH --session ID --tool NAME --args JSON
//!   neo-toolprobe --socket PATH --session ID --drop
//!   neo-toolprobe --socket PATH --session ID --exec-code FILE [--timeout S]
//!   neo-toolprobe --socket PATH --session ID --steps JSON [--process pty|nopty]
//!   neo-toolprobe --mcp-socket PATH --mcp-run FILE
//!
//! `--mcp-run` drives the MCP daemon (`neo-toolrunner --mcp`) through the
//! client the server uses. FILE is
//! `{"also": [{server, ...}], "start": {server, command, args, env, limits},
//! "calls": [{"tool", "args"}], "hold_s": 0}`; the probe first starts each
//! `also` server (same fields as `start`) on the same connection and prints
//! `{"also": <server>, "started": true}` or `{"also": <server>, "error":
//! <code>}` for each (they only take a place: the daemon serves one connection
//! at a time, so this is how `max_live` is exercised); then it starts the
//! server (`{"error": <code>}` if refused, else `{"isolation": <level>}`, as the
//! daemon reported it), plays `initialize`,
//! `notifications/initialized` and one `tools/call` per call as raw JSON-RPC,
//! prints one JSON line per call (`{"tool", "result"}` or `{"tool", "error"}`),
//! waits `hold_s` seconds, stops the server and prints
//! `{"exited": {code, signal, stderr_tail, dropped_lines, lost}}`, then stops
//! the `also` servers. Requests of the MCP server are answered `-32601`.
//! Exit status: 0 when every start succeeded and every call got a result, 1
//! otherwise, 2 usage error or daemon unreachable.
//!
//! `--exec-code` runs the Python script FILE through `execute_code` and plays
//! a server that REFUSES every nested tool call (`ok:false`, no approval card
//! can be answered here): the script sees a `ToolError`, nothing a script asks
//! for is ever run, and the tools it asked for are listed in the first line
//! (`callbacks=<n> tools=<a,b,...>`, written by the probe, never by the
//! script). What the daemon refuses by itself (a forged `execute_code`, the
//! 51st call) never reaches the probe and is not counted.
//!
//! `--steps` plays several calls on ONE connection, as the server would for a session, with the
//! background-process policy of a server that enabled `tools.process` (`--process pty` also
//! allows a terminal). JSON: `[{"tool", "args", "session"?, "sleep_ms"?} | {"drop": "<session>"}]`;
//! it prints `STEP <i> ok=<bool>`, the text, then `END` for each step. The connection ends with the
//! probe: the daemon then kills every background process (what the criteria 31 to 33 check).
//!
//! Output: a first line `ok=<bool> truncated=<bool> bytes=<n>` (`--exec-code`
//! adds `callbacks=<n> tools=<list>` before `bytes=`), then the tool's text.
//! Exit status: 0 the call succeeded, 1 the tool reported a failure, 2 usage
//! error or daemon unreachable. It holds no secret: the approval step belongs
//! to the server and is not part of this path.

#[cfg(unix)]
fn main() {
    use std::process::exit;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use neo_core::{Tool, ToolCtx};
    use neo_tools::client::{ClientCaps, ToolClient};
    use neo_tools::proxy::ProxyTool;
    use serde_json::{json, Value};
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    fn usage(msg: &str) -> ! {
        eprintln!("neo-toolprobe: {msg}");
        eprintln!(
            "usage: neo-toolprobe --socket PATH --session ID \
             (--command CMD [--timeout S] | --tool NAME --args JSON | --drop | \
             --exec-code FILE [--timeout S])"
        );
        exit(2);
    }

    /// Runs the script; every nested call is refused and recorded.
    async fn run_script(
        client: &Arc<ToolClient>,
        session: &str,
        args: Value,
        timeout: Option<u64>,
    ) -> i32 {
        use std::sync::Mutex;

        use neo_tools::client::{BoxFuture, CallbackAnswer, CallbackReq};
        use neo_tools::wire::Limits;

        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let handler = {
            let seen = seen.clone();
            move |req: CallbackReq| -> BoxFuture<'static, CallbackAnswer> {
                let seen = seen.clone();
                Box::pin(async move {
                    seen.lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push(req.tool);
                    CallbackAnswer {
                        ok: false,
                        content: "refused by neo-toolprobe: no approval card can be answered here"
                            .to_string(),
                    }
                })
            }
        };
        let (tx, mut rx) = mpsc::channel(64);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let r = client
            .exec_with_callbacks(
                session,
                "probe",
                neo_tools::code::NAME,
                args,
                Limits {
                    timeout_s: timeout.unwrap_or(30).clamp(1, 300),
                    max_output: 50 * 1024,
                },
                tx,
                &CancellationToken::new(),
                handler,
            )
            .await;
        let tools = seen.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let list = format!("callbacks={} tools={}", tools.len(), tools.join(","));
        match r {
            Ok(out) => {
                println!(
                    "ok=true truncated={} {list} bytes={}",
                    out.truncated,
                    out.content.len()
                );
                println!("{}", out.content);
                0
            }
            Err(e) => {
                let e = e.to_string();
                println!("ok=false truncated=false {list} bytes={}", e.len());
                println!("{e}");
                1
            }
        }
    }

    if std::env::args().any(|a| a == "--mcp-socket" || a == "--mcp-run") {
        exit(mcp::main());
    }

    let (mut socket, mut session, mut command, mut timeout, mut tool, mut args) =
        (None, None, None, None, None, None);
    let mut exec_code: Option<String> = None;
    let mut steps: Option<Value> = None;
    let mut pty = false;
    let mut drop = false;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        if a == "--drop" {
            drop = true;
            continue;
        }
        let Some(v) = it.next() else {
            usage(&format!("{a} needs a value"))
        };
        match a.as_str() {
            "--socket" => socket = Some(v),
            "--session" => session = Some(v),
            "--command" => command = Some(v),
            "--timeout" => match v.parse::<u64>() {
                Ok(n) => timeout = Some(n),
                Err(_) => usage("--timeout needs a number"),
            },
            "--exec-code" => exec_code = Some(v),
            "--process" => pty = v == "pty",
            "--steps" => match serde_json::from_str::<Value>(&v) {
                Ok(j) if j.is_array() => steps = Some(j),
                _ => usage("--steps needs a JSON array"),
            },
            "--tool" => tool = Some(v),
            "--args" => match serde_json::from_str::<Value>(&v) {
                Ok(j) => args = Some(j),
                Err(e) => usage(&format!("--args is not JSON: {e}")),
            },
            _ => usage(&format!("unexpected argument {a}")),
        }
    }
    let (Some(socket), Some(session)) = (socket, session) else {
        usage("--socket and --session are required")
    };
    let (tool, args) = match (command, tool, args, drop) {
        (None, None, None, false) if steps.is_some() => (String::new(), Value::Null),
        (None, None, None, false) if exec_code.is_some() => {
            let path = exec_code.clone().unwrap_or_default();
            match std::fs::read_to_string(&path) {
                Ok(code) => (neo_tools::code::NAME.to_string(), json!({ "code": code })),
                Err(e) => usage(&format!("cannot read the script {path}: {e}")),
            }
        }
        _ if exec_code.is_some() => usage("--exec-code excludes --command, --tool and --drop"),
        (Some(c), None, None, false) => {
            let mut a = json!({ "command": c });
            if let Some(t) = timeout {
                a["timeout_s"] = json!(t);
            }
            ("shell_exec".to_string(), a)
        }
        (None, Some(t), Some(a), false) => (t, a),
        (None, None, None, true) => (String::new(), Value::Null),
        _ => usage("give exactly one of --command, --tool with --args, --drop"),
    };

    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("neo-toolprobe: cannot start the runtime: {e}");
            exit(2);
        }
    };
    let code = runtime.block_on(async move {
        let client = Arc::new(ToolClient::connect(&socket, ClientCaps::default()));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !client.is_available() {
            if Instant::now() >= deadline {
                eprintln!("neo-toolprobe: the tool daemon is unreachable");
                return 2;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if drop {
            return match client.workspace_drop(&session).await {
                Ok(()) => {
                    println!("ok=true truncated=false bytes=0");
                    0
                }
                Err(e) => {
                    println!("ok=false truncated=false bytes=0");
                    eprintln!("neo-toolprobe: {e}");
                    1
                }
            };
        }
        if exec_code.is_some() {
            return run_script(&client, &session, args, timeout).await;
        }
        if let Some(steps) = steps {
            return run_steps(&client, &session, steps, pty).await;
        }
        let Some(proxy) = ProxyTool::new(client.clone(), &tool) else {
            eprintln!("neo-toolprobe: unknown tool {tool}");
            return 2;
        };
        let (tx, mut rx) = mpsc::channel(64);
        // Progress is not shown; drain it so the call never waits on it.
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let ctx = ToolCtx {
            session_id: session,
            call_id: "probe".to_string(),
            cancel: CancellationToken::new(),
            progress: tx,
            host: None,
        };
        match proxy.call(ctx, args).await {
            Ok(out) => {
                println!(
                    "ok=true truncated={} bytes={}",
                    out.truncated,
                    out.content.len()
                );
                println!("{}", out.content);
                0
            }
            Err(e) => {
                println!("ok=false truncated=false bytes={}", e.len());
                println!("{e}");
                1
            }
        }
    });
    exit(code);
}

/// `--steps`: several calls on one connection (see the header).
#[cfg(unix)]
async fn run_steps(
    client: &std::sync::Arc<neo_tools::client::ToolClient>,
    default_session: &str,
    steps: serde_json::Value,
    pty: bool,
) -> i32 {
    use neo_core::{Tool, ToolCtx};
    use neo_tools::daemon::process::ProcPolicy;
    use neo_tools::proxy::ProxyTool;
    use tokio_util::sync::CancellationToken;

    let policy = ProcPolicy {
        enabled: true,
        max_session: 4,
        max_total: 16,
        lifetime_s: 3600,
        pty,
    };
    let mut worst = 0;
    let mut last_id: Option<String> = None;
    for (i, st) in steps.as_array().into_iter().flatten().enumerate() {
        if let Some(ms) = st["sleep_ms"].as_u64() {
            tokio::time::sleep(std::time::Duration::from_millis(ms.min(30_000))).await;
        }
        if let Some(sess) = st["drop"].as_str() {
            let ok = client.workspace_drop(sess).await.is_ok();
            println!("STEP {i} ok={ok}\ndrop\nEND");
            continue;
        }
        let sess = st["session"]
            .as_str()
            .unwrap_or(default_session)
            .to_string();
        let Some(tool) = st["tool"].as_str() else {
            println!("STEP {i} ok=false\nno tool\nEND");
            worst = 1;
            continue;
        };
        let Some(proxy) = ProxyTool::new(client.clone(), tool) else {
            println!("STEP {i} ok=false\nunknown tool\nEND");
            worst = 1;
            continue;
        };
        let proxy = proxy.with_proc(policy.clone());
        // `$ID` stands for the last process id a step printed (only the daemon knows it).
        let raw = st["args"]
            .to_string()
            .replace("$ID", last_id.as_deref().unwrap_or("none"));
        let args = proxy.prepare_args(
            &sess,
            serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null),
        );
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let ctx = ToolCtx {
            session_id: sess,
            call_id: format!("step{i}"),
            cancel: CancellationToken::new(),
            progress: tx,
            host: None,
        };
        match proxy.call(ctx, args).await {
            Ok(out) => {
                if let Some(id) = out
                    .content
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .find(|w| {
                        w.len() == 9
                            && w.starts_with('p')
                            && w[1..].bytes().all(|b| b.is_ascii_hexdigit())
                    })
                {
                    last_id = Some(id.to_string());
                }
                println!("STEP {i} ok=true\n{}\nEND", out.content);
            }
            Err(e) => {
                println!("STEP {i} ok=false\n{e}\nEND");
                worst = 1;
            }
        }
    }
    worst
}

/// `--mcp-socket PATH --mcp-run FILE`.
#[cfg(unix)]
mod mcp {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use neo_tools::mcp_client::{McpDaemonClient, McpPolicy, McpStdioHandle};
    use neo_tools::wire::McpLimits;
    use serde::Deserialize;
    use serde_json::{json, Value};

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Start {
        server: String,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        limits: McpLimits,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Call {
        tool: String,
        #[serde(default)]
        args: Value,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Run {
        #[serde(default)]
        also: Vec<Start>,
        start: Start,
        #[serde(default)]
        calls: Vec<Call>,
        #[serde(default)]
        hold_s: u64,
    }

    /// Longest wait for one answer of the MCP server.
    const ANSWER_WAIT: Duration = Duration::from_secs(60);

    fn usage(msg: &str) -> i32 {
        eprintln!("neo-toolprobe: {msg}");
        eprintln!("usage: neo-toolprobe --mcp-socket PATH --mcp-run FILE");
        2
    }

    pub fn main() -> i32 {
        let (mut socket, mut run) = (None, None);
        let mut it = std::env::args().skip(1);
        while let Some(a) = it.next() {
            let Some(v) = it.next() else {
                return usage(&format!("{a} needs a value"));
            };
            match a.as_str() {
                "--mcp-socket" => socket = Some(v),
                "--mcp-run" => run = Some(v),
                _ => return usage(&format!("unexpected argument {a} with --mcp-socket")),
            }
        }
        let (Some(socket), Some(run)) = (socket, run) else {
            return usage("--mcp-socket and --mcp-run go together");
        };
        let text = match std::fs::read_to_string(&run) {
            Ok(t) => t,
            Err(e) => return usage(&format!("cannot read {run}: {e}")),
        };
        let run: Run = match serde_json::from_str(&text) {
            Ok(r) => r,
            Err(e) => return usage(&format!("invalid run file: {e}")),
        };
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("neo-toolprobe: cannot start the runtime: {e}");
                return 2;
            }
        };
        runtime.block_on(play(socket, run))
    }

    /// Waits for the answer to `id`; requests of the server get `-32601`,
    /// notifications are skipped.
    async fn answer(h: &McpStdioHandle, id: u64) -> Result<Value, String> {
        let wait = async {
            loop {
                let Some(m) = h.recv().await else {
                    return Err("the MCP server exited".to_string());
                };
                if m.get("method").is_some() {
                    if let Some(rid) = m.get("id") {
                        let _ = h.send(json!({"jsonrpc": "2.0", "id": rid,
                            "error": {"code": -32601, "message": "Method not found"}}));
                    }
                    continue;
                }
                if m.get("id") == Some(&json!(id)) {
                    return Ok(m);
                }
            }
        };
        tokio::time::timeout(ANSWER_WAIT, wait)
            .await
            .unwrap_or_else(|_| Err("no answer in time".to_string()))
    }

    async fn rpc(
        h: &McpStdioHandle,
        id: u64,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        h.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let m = answer(h, id).await?;
        match m.get("result") {
            Some(r) => Ok(r.clone()),
            None => Err(m.get("error").cloned().unwrap_or(Value::Null).to_string()),
        }
    }

    async fn play(socket: String, run: Run) -> i32 {
        let client = McpDaemonClient::connect(&socket);
        if !client.wait_ready(Duration::from_secs(10)).await {
            eprintln!("neo-toolprobe: the MCP daemon is unreachable");
            return 2;
        }
        let policy = McpPolicy::default();
        let mut status = 0;
        let mut also = Vec::new();
        for a in run.also {
            match client
                .start(&a.server, &a.command, &a.args, &a.env, a.limits, &policy)
                .await
            {
                Ok(h) => {
                    println!("{}", json!({"also": a.server, "started": true}));
                    also.push(h);
                }
                Err(code) => {
                    status = 1;
                    println!("{}", json!({"also": a.server, "error": code}));
                }
            }
        }
        let s = run.start;
        let h = match client
            .start(&s.server, &s.command, &s.args, &s.env, s.limits, &policy)
            .await
        {
            Ok(h) => h,
            Err(code) => {
                println!("{}", json!({"error": code}));
                for a in &also {
                    let _ = a.stop().await;
                }
                return 1;
            }
        };
        println!("{}", json!({"isolation": h.isolation().as_str()}));
        let init = rpc(
            &h,
            1,
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "neo-toolprobe", "version": "0"}}),
        )
        .await;
        match init {
            Ok(_) => {
                let _ = h.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
                for (i, c) in run.calls.into_iter().enumerate() {
                    let r = rpc(
                        &h,
                        i as u64 + 2,
                        "tools/call",
                        json!({"name": c.tool, "arguments": c.args}),
                    )
                    .await;
                    match r {
                        Ok(result) => println!("{}", json!({"tool": c.tool, "result": result})),
                        Err(e) => {
                            status = 1;
                            println!("{}", json!({"tool": c.tool, "error": e}));
                        }
                    }
                }
            }
            Err(e) => {
                status = 1;
                println!("{}", json!({"initialize": {"error": e}}));
            }
        }
        if run.hold_s > 0 {
            tokio::time::sleep(Duration::from_secs(run.hold_s.min(3600))).await;
        }
        let exited = match h.stop().await {
            Some(x) => json!({"code": x.code, "signal": x.signal, "stderr_tail": x.stderr_tail,
                              "dropped_lines": x.dropped_lines, "lost": x.lost}),
            None => Value::Null,
        };
        println!("{}", json!({ "exited": exited }));
        for a in &also {
            let _ = a.stop().await;
        }
        status
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("neo-toolprobe only runs on Linux");
    std::process::exit(2);
}
