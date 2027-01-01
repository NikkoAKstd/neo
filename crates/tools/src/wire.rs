//! Wire protocol between the server and the tool daemon: one JSON object per
//! line, at most [`MAX_FRAME`] bytes per line, `op` as the tag.
//!
//! This module is the single source of truth for both sides and does not
//! depend on `neo-core`, so the daemon can reuse it as is. Requests (parsed
//! by the daemon) reject unknown fields; responses (parsed by the server) are
//! lenient so an older server tolerates new daemon fields.

use crate::netprobe::{Probe, Wire as ProbeWire};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

/// Largest accepted line, newline excluded: 1 MiB.
/// A cut that leaves half a token must not leak it: the server masks secrets by their shape or
/// exact value AFTER the cut, so the start of a key cut in two would pass. Longest run given up.
pub const CUT_TOKEN_MAX: usize = 128;

/// After a cut at the END of `s`: drops the last partial word (a run without whitespace of at
/// most [`CUT_TOKEN_MAX`] bytes, preceded by whitespace).
pub fn drop_partial_tail(mut s: String) -> String {
    let run = s.len() - s.trim_end_matches(|c: char| !c.is_whitespace()).len();
    if run > 0 && run <= CUT_TOKEN_MAX && run < s.len() {
        s.truncate(s.len() - run);
    }
    s
}

/// After a cut at the START of `s`: drops the first partial word, same rule.
pub fn drop_partial_head(s: String) -> String {
    let run = s.len() - s.trim_start_matches(|c: char| !c.is_whitespace()).len();
    if run > 0 && run <= CUT_TOKEN_MAX && run < s.len() {
        return s[run..].to_string();
    }
    s
}

pub const MAX_FRAME: usize = 1024 * 1024;

/// Largest MCP message (one line of a stdio server, one `message` sent to
/// it): 960 KiB, so that a message always fits a [`MAX_FRAME`] frame with
/// its envelope.
pub const MCP_MAX_MESSAGE_BYTES: usize = 983_040;
/// Bytes of a stdio MCP server's stderr kept (the last ones), returned in
/// [`Response::McpExited`].
pub const MCP_STDERR_TAIL: usize = 8192;

fn yes() -> bool {
    true
}

fn is_yes(b: &bool) -> bool {
    *b
}

fn is_no(b: &bool) -> bool {
    !*b
}

/// What one stdio MCP server may use of the machine's files, besides its own folder (always writable)
/// and never the folder of another server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpFiles {
    /// `None`: what the account of the daemon can read. `Some`: the system's folders and these.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<Vec<String>>,
    /// Also writable, where the service itself may write.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub write: Vec<String>,
}

impl McpFiles {
    pub fn is_default(&self) -> bool {
        *self == McpFiles::default()
    }
}

/// How far the daemon keeps a stdio MCP server from the others, on this kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpIsolation {
    /// Files, secrets, memory, processes, signals and limits of the others are out of reach.
    Full,
    /// As `Full`, but another server can still be sent a signal (Linux before 6.12).
    Partial,
    /// Nothing but the account they share: a server can read the secrets of the others.
    Shared,
}

impl McpIsolation {
    pub fn as_str(self) -> &'static str {
        match self {
            McpIsolation::Full => "full",
            McpIsolation::Partial => "partial",
            McpIsolation::Shared => "shared",
        }
    }
}

/// Resource limits of one stdio MCP server (its sub-cgroup).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpLimits {
    /// `memory.max`, bytes (swap disabled).
    pub memory_max_bytes: u64,
    /// `pids.max`.
    pub tasks_max: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Wall-clock limit of the call, in seconds.
    pub timeout_s: u64,
    /// Cap on the bytes of output returned.
    pub max_output: usize,
}

/// Server to daemon. `Debug` is written by hand: it never shows the values
/// of `McpStart.env` (secrets) nor the content of `McpSend.message`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Exec {
        call_id: String,
        session_id: String,
        tool: String,
        args: Value,
        limits: Limits,
        /// Secrets passed from the server (from \`tools.secrets_passthrough\`).
        /// The daemon injects these into the tool's environment.
        #[serde(default)]
        env_secrets: std::collections::BTreeMap<String, String>,
    },
    Cancel {
        call_id: String,
    },
    WorkspaceDrop {
        session_id: String,
    },
    /// Struct variant (not unit) so `deny_unknown_fields` applies to it.
    Ping {},
    /// The server's answer to a [`Response::Callback`] of the same `call_id`
    /// and `cb_id`. `ok:false` carries the error text in `content`.
    CallbackResult {
        call_id: String,
        cb_id: String,
        ok: bool,
        content: String,
    },
    /// MCP role only: can this daemon reach `host:port` (`neo doctor --network`)? Answered by
    /// [`Response::NetProbed`] with the same `seq`.
    NetProbe {
        seq: u64,
        host: String,
        port: u16,
        wire: ProbeWire,
    },
    /// MCP role only: starts the stdio MCP server `server` (one name, one
    /// process). `env` holds the server's declared variables, secrets
    /// included: the daemon never logs it. `seq` is chosen by the client and
    /// echoed in the `McpStarted` or `McpError` answering this start.
    McpStart {
        server: String,
        #[serde(default)]
        seq: u64,
        command: String,
        args: Vec<String>,
        env: std::collections::BTreeMap<String, String>,
        limits: McpLimits,
        /// `false`: in an empty network namespace, or not at all.
        #[serde(default = "yes", skip_serializing_if = "is_yes")]
        network: bool,
        #[serde(default, skip_serializing_if = "McpFiles::is_default")]
        files: McpFiles,
        /// Refused (`mcp_isolation_refused`) unless the isolation is [`McpIsolation::Full`].
        #[serde(default, skip_serializing_if = "is_no")]
        require_isolation: bool,
    },
    /// MCP role only: one message written as a line to the server's stdin.
    /// The daemon does not interpret it.
    McpSend {
        server: String,
        message: Value,
    },
    /// MCP role only: stops the server (`SIGTERM` to its group, then kill).
    McpStop {
        server: String,
    },
    /// Engine role only (`neo-toolrunner --engine`): runs one external harness (a coding-agent
    /// CLI) as a process of the engine uid. One run per connection; the connection closing stops it.
    /// `program` is a bare name looked up in the daemon's own directories, never a path. `env` holds
    /// the harness' variables, secrets included: the daemon never logs it.
    EngineStart {
        run: String,
        program: String,
        args: Vec<String>,
        env: std::collections::BTreeMap<String, String>,
        cwd: EngineCwd,
        /// Written to the process' stdin, which is then closed.
        #[serde(default)]
        stdin: Option<String>,
        limits: EngineLimits,
    },
    /// Engine role only: stops the run (`SIGTERM` to its group, then kill).
    EngineStop {
        run: String,
    },
}

/// Where a harness works. The daemon, never the server, decides what the names mean.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EngineCwd {
    /// A folder declared in the daemon's own roots (`--root`, roots file): `name` plus a relative path
    /// below it. Only a root served read-write is accepted.
    Root {
        name: String,
        #[serde(default)]
        rel: String,
    },
    /// The daemon's private workspace of this session.
    Workspace { session: String },
}

/// Resource limits of one harness run (its sub-cgroup).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineLimits {
    /// `memory.max`, bytes (swap disabled).
    pub memory_max_bytes: u64,
    /// `pids.max`.
    pub tasks_max: u32,
    /// Wall-clock limit, seconds (1..=7200).
    pub timeout_secs: u32,
    /// `setpriority` value, 0..=19.
    pub nice: i32,
}

/// Daemon to server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Response {
    Progress {
        call_id: String,
        chunk: String,
    },
    /// Final answer of a call. `ok:false` still carries the output (for
    /// example the partial output of an interrupted command).
    Result {
        call_id: String,
        ok: bool,
        content: String,
        truncated: bool,
    },
    /// The call could not run. `call_id` is empty for frame-level errors that
    /// are not tied to a call.
    Error {
        call_id: String,
        code: String,
    },
    Pong,
    /// The answer to a [`Request::NetProbe`].
    NetProbed {
        seq: u64,
        probe: Probe,
    },
    /// The daemon no longer waits for this callback (its request was
    /// abandoned: timeout or dropped); the server may stop working on it. A
    /// later `CallbackResult` for it is ignored.
    CallbackCancel {
        call_id: String,
        cb_id: String,
    },
    /// A running call asks the server to run a tool (nested call). The server
    /// answers with [`Request::CallbackResult`]. `cb_id` is unique within the
    /// call.
    Callback {
        call_id: String,
        cb_id: String,
        tool: String,
        args: Value,
    },
    /// MCP role: the server's process runs (answer to the `McpStart` of
    /// the same `seq`).
    McpStarted {
        server: String,
        #[serde(default)]
        seq: u64,
        /// Absent: a daemon that does not isolate the servers from each other.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        isolation: Option<McpIsolation>,
    },
    /// MCP role: one line of the server's stdout, parsed as JSON and passed
    /// through untouched.
    McpMessage {
        server: String,
        message: Value,
    },
    /// MCP role: the server's process is gone, and every process it started
    /// with it. Last message about this server; its name is free again.
    McpExited {
        server: String,
        code: Option<i32>,
        signal: Option<i32>,
        /// Last [`MCP_STDERR_TAIL`] bytes of stderr (lossy UTF-8).
        stderr_tail: String,
        /// stdout lines dropped: longer than [`MCP_MAX_MESSAGE_BYTES`], not
        /// UTF-8, or not JSON.
        #[serde(default)]
        dropped_lines: u64,
    },
    /// MCP role: a request about `server` was refused. `code` is one of
    /// `mcp_limit`, `mcp_exists`, `mcp_unknown`, `mcp_not_absolute`,
    /// `mcp_not_executable`, `mcp_launcher_refused`, `mcp_spawn_failed`,
    /// `mcp_cgroup_failed`, `mcp_isolation_refused` (this kernel cannot give what was asked),
    /// `mcp_files_refused` (a folder of `files` is missing or never granted), `mcp_bad_request` (name, environment, arguments
    /// or limits out of bounds), `mcp_backlog` (the server does not read its
    /// stdin), `role_refused` (sent by the tool daemon). `request` names the
    /// refused request (`start`, `send`, `stop`) and, for a start, `seq` is
    /// the one of that `McpStart`: a refusal of a send or of another start is
    /// never taken for the failure of a pending start.
    McpError {
        server: String,
        code: String,
        #[serde(default)]
        request: String,
        #[serde(default)]
        seq: u64,
    },
    /// Engine role: the harness' process runs (answer to the `EngineStart` of `run`).
    EngineStarted {
        run: String,
    },
    /// Engine role: one line of the harness' stdout, as it wrote it (not necessarily JSON).
    EngineLine {
        run: String,
        line: String,
    },
    /// Engine role: the last frame of a run.
    EngineExited {
        run: String,
        code: Option<i32>,
        signal: Option<i32>,
        /// Last bytes of stderr (lossy UTF-8); for the server's log, never for the user.
        stderr_tail: String,
        /// stdout lines dropped: longer than [`MCP_MAX_MESSAGE_BYTES`] or not UTF-8.
        #[serde(default)]
        dropped_lines: u64,
        /// The run hit its wall-clock limit and was stopped.
        #[serde(default)]
        timed_out: bool,
    },
    /// Engine role: a request about `run` was refused. `code` is one of `engine_exists`,
    /// `engine_bad_request`, `engine_unknown_program`, `engine_bad_cwd`, `engine_root_readonly`,
    /// `engine_limit`, `engine_spawn_failed`, `engine_cgroup_failed`, `role_refused`.
    EngineError {
        run: String,
        code: String,
    },
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Request::NetProbe {
                seq,
                host,
                port,
                wire,
            } => f
                .debug_struct("NetProbe")
                .field("seq", seq)
                .field("host", host)
                .field("port", port)
                .field("wire", wire)
                .finish(),
            Request::Exec {
                call_id,
                session_id,
                tool,
                args,
                limits,
                env_secrets: _,
            } => f
                .debug_struct("Exec")
                .field("call_id", call_id)
                .field("session_id", session_id)
                .field("tool", tool)
                // `cli_run` carries secrets in its arguments: never shown.
                .field(
                    "args",
                    // `write_bytes` carries file content (an image): never shown either.
                    if tool == "cli_run" || tool == "write_bytes" {
                        &"<redacted>" as &dyn std::fmt::Debug
                    } else {
                        args
                    },
                )
                .field("limits", limits)
                .finish(),
            Request::Cancel { call_id } => {
                f.debug_struct("Cancel").field("call_id", call_id).finish()
            }
            Request::WorkspaceDrop { session_id } => f
                .debug_struct("WorkspaceDrop")
                .field("session_id", session_id)
                .finish(),
            Request::Ping {} => f.write_str("Ping"),
            Request::CallbackResult {
                call_id,
                cb_id,
                ok,
                content,
            } => f
                .debug_struct("CallbackResult")
                .field("call_id", call_id)
                .field("cb_id", cb_id)
                .field("ok", ok)
                .field("content", content)
                .finish(),
            Request::EngineStart {
                run, program, cwd, ..
            } => f
                .debug_struct("EngineStart")
                .field("run", run)
                .field("program", program)
                .field("cwd", cwd)
                .finish_non_exhaustive(),
            Request::EngineStop { run } => f.debug_struct("EngineStop").field("run", run).finish(),
            Request::McpStart {
                server,
                seq,
                command,
                args,
                env,
                limits,
                network,
                files,
                require_isolation,
            } => f
                .debug_struct("McpStart")
                .field("network", network)
                .field("files", files)
                .field("require_isolation", require_isolation)
                .field("server", server)
                .field("seq", seq)
                .field("command", command)
                .field("args", &format_args!("<{} arguments>", args.len()))
                .field("env", &env.keys().collect::<Vec<_>>())
                .field("limits", limits)
                .finish(),
            Request::McpSend { server, .. } => f
                .debug_struct("McpSend")
                .field("server", server)
                .field("message", &format_args!("<redacted>"))
                .finish(),
            Request::McpStop { server } => {
                f.debug_struct("McpStop").field("server", server).finish()
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("frame larger than {MAX_FRAME} bytes")]
    TooLarge,
    #[error("frame is not valid JSON for this protocol: {0}")]
    Invalid(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

impl Request {
    /// Parses one line (with or without the trailing newline).
    pub fn parse(line: &[u8]) -> Result<Request, FrameError> {
        Ok(serde_json::from_slice(line)?)
    }
}

impl Response {
    pub fn parse(line: &[u8]) -> Result<Response, FrameError> {
        Ok(serde_json::from_slice(line)?)
    }
}

/// Serializes a message as one line including the newline, refusing frames
/// over [`MAX_FRAME`].
pub fn encode<T: Serialize>(msg: &T) -> Result<Vec<u8>, FrameError> {
    let mut b = serde_json::to_vec(msg)?;
    if b.len() > MAX_FRAME {
        return Err(FrameError::TooLarge);
    }
    b.push(b'\n');
    Ok(b)
}

/// Reads one line into `buf` (cleared first, newline not included) while never
/// holding more than `max` bytes: an over-long line fails with
/// [`FrameError::TooLarge`] as soon as it crosses the limit, without reading
/// the rest. `Ok(false)` is end of stream (a trailing unterminated fragment is
/// discarded). Wrap the socket in a small `BufReader`; memory use is then
/// `max` plus the reader buffer, whatever the peer sends.
pub async fn read_frame<R: AsyncBufRead + Unpin>(
    r: &mut R,
    buf: &mut Vec<u8>,
    max: usize,
) -> Result<bool, FrameError> {
    buf.clear();
    loop {
        let chunk = r.fill_buf().await?;
        if chunk.is_empty() {
            buf.clear();
            return Ok(false);
        }
        let (take, done) = match chunk.iter().position(|b| *b == b'\n') {
            Some(i) => (i, true),
            None => (chunk.len(), false),
        };
        if buf.len() + take > max {
            return Err(FrameError::TooLarge);
        }
        buf.extend_from_slice(&chunk[..take]);
        r.consume(take + usize::from(done));
        if done {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, BufReader};

    #[test]
    fn request_round_trips_with_op_tag() {
        let r = Request::Exec {
            call_id: "c".into(),
            session_id: "s".into(),
            tool: "read_file".into(),
            args: json!({"path": "a"}),
            limits: Limits {
                timeout_s: 5,
                max_output: 10,
            },
            env_secrets: std::collections::BTreeMap::new(),
        };
        let v: Value = serde_json::from_slice(&encode(&r).unwrap()).unwrap();
        assert_eq!(v["op"], "exec");
        assert_eq!(
            Request::parse(&encode(&r).unwrap()).unwrap(),
            r,
            "newline is tolerated"
        );
        let v: Value = serde_json::from_slice(&encode(&Request::Ping {}).unwrap()).unwrap();
        assert_eq!(v, json!({"op": "ping"}));
        let v: Value = serde_json::from_slice(
            &encode(&Request::WorkspaceDrop {
                session_id: "s".into(),
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(v["op"], "workspace_drop");
    }

    #[test]
    fn requests_are_strict() {
        for bad in [
            r#"{"op":"ping","extra":1}"#,
            r#"{"op":"cancel","call_id":"c","extra":1}"#,
            r#"{"op":"nope"}"#,
            r#"{"call_id":"c"}"#,
            r#"{"op":"exec","call_id":"c","session_id":"s","tool":"t","args":{},"limits":{"timeout_s":1,"max_output":1,"x":2}}"#,
            r#"{"op":"exec","call_id":"c","tool":"t","args":{},"limits":{"timeout_s":1,"max_output":1}}"#,
            "garbage",
        ] {
            assert!(Request::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn callback_frames_round_trip_and_requests_stay_strict() {
        let r = Request::CallbackResult {
            call_id: "c".into(),
            cb_id: "cb1".into(),
            ok: true,
            content: "x".into(),
        };
        let v: Value = serde_json::from_slice(&encode(&r).unwrap()).unwrap();
        assert_eq!(v["op"], "callback_result");
        assert_eq!(Request::parse(&encode(&r).unwrap()).unwrap(), r);
        let bad =
            br#"{"op":"callback_result","call_id":"c","cb_id":"1","ok":true,"content":"","x":1}"#;
        assert!(Request::parse(bad).is_err());
        let c = Response::Callback {
            call_id: "c".into(),
            cb_id: "cb1".into(),
            tool: "read_file".into(),
            args: json!({"path": "a"}),
        };
        let v: Value = serde_json::from_slice(&encode(&c).unwrap()).unwrap();
        assert_eq!(v["op"], "callback");
        assert_eq!(Response::parse(&encode(&c).unwrap()).unwrap(), c);
    }

    #[test]
    fn responses_are_lenient_about_extra_fields() {
        let r = Response::parse(br#"{"op":"pong","new":1}"#).unwrap();
        assert_eq!(r, Response::Pong);
        assert!(Response::parse(br#"{"op":"unknown"}"#).is_err());
    }

    #[test]
    fn encode_refuses_oversized_frames() {
        let r = Request::Cancel {
            call_id: "x".repeat(MAX_FRAME),
        };
        assert!(matches!(encode(&r), Err(FrameError::TooLarge)));
    }

    #[tokio::test]
    async fn read_frame_splits_lines_and_reports_eof() {
        let mut r = BufReader::with_capacity(8, &b"ab\n\ncd\nrest"[..]);
        let mut buf = Vec::new();
        assert!(read_frame(&mut r, &mut buf, 16).await.unwrap());
        assert_eq!(buf, b"ab");
        assert!(read_frame(&mut r, &mut buf, 16).await.unwrap());
        assert_eq!(buf, b"");
        assert!(read_frame(&mut r, &mut buf, 16).await.unwrap());
        assert_eq!(buf, b"cd");
        assert!(!read_frame(&mut r, &mut buf, 16).await.unwrap());
    }

    #[tokio::test]
    async fn read_frame_accepts_exactly_max_and_rejects_one_more() {
        let mut ok = vec![b'a'; 100];
        ok.push(b'\n');
        let mut r = BufReader::with_capacity(7, &ok[..]);
        let mut buf = Vec::new();
        assert!(read_frame(&mut r, &mut buf, 100).await.unwrap());
        assert_eq!(buf.len(), 100);
        let mut r = BufReader::with_capacity(7, &ok[..]);
        assert!(matches!(
            read_frame(&mut r, &mut buf, 99).await,
            Err(FrameError::TooLarge)
        ));
    }

    #[tokio::test]
    async fn read_frame_stops_reading_an_endless_line_at_the_limit() {
        // An endless stream without newline: must fail after about `max`
        // bytes, not read forever or buffer without bound.
        let mut r = BufReader::with_capacity(4096, tokio::io::repeat(b'x'));
        let mut buf = Vec::new();
        let res = read_frame(&mut r, &mut buf, MAX_FRAME).await;
        assert!(matches!(res, Err(FrameError::TooLarge)));
        assert!(buf.len() <= MAX_FRAME);
        assert!(buf.capacity() < 4 * MAX_FRAME);
        // Still usable as a plain reader afterwards.
        let mut one = [0u8; 1];
        r.read_exact(&mut one).await.unwrap();
    }
}

#[cfg(test)]
mod cut_tests {
    use super::*;

    #[test]
    fn a_cut_never_leaves_half_a_token() {
        let key = "sk-live-0123456789abcdef";
        let cut = format!("result: {}", &key[..10]);
        assert_eq!(drop_partial_tail(cut), "result: ");
        assert_eq!(drop_partial_head("456789abcdef rest".into()), " rest");
        // A whole line without any space is kept (nothing to anchor on).
        assert_eq!(drop_partial_tail("abcdef".into()), "abcdef");
        // A clean boundary loses nothing.
        assert_eq!(drop_partial_tail("a b ".into()), "a b ");
    }
}
