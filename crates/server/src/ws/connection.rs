//! One WebSocket connection: reader loop, writer loop and in-flight
//! handlers, all in a single `JoinSet` that is cancelled when the connection
//! ends. No detached `tokio::spawn` anywhere.
//!
//! Closing semantics:
//! - client Close / EOF: normal end (1000 is echoed by the writer);
//! - no frame of any kind (data, ping, pong) within `idle_timeout`: 1001;
//! - read error (oversized message, bad framing): 1009;
//! - outbound queue full (peer not reading) or a write stalled for
//!   `write_timeout`: 1013, the stuck send is abandoned and the socket dropped;
//! - what the login may do changed (disabled, other role, conversations taken away): 1008. The client comes
//!   back with a new ticket, or is refused one. What it was still receiving stops with the socket.
//!
//! Handlers can hand connection-scoped tasks to this loop through
//! `Ctx::spawn`; they run in the same `JoinSet` and are aborted with it.
//! Turns are NOT such tasks: they belong to the session and run under the
//! server's `TurnSupervisor`, so closing a connection does not cancel them.
//!
//! Every outbound frame (responses and events) goes through one bounded
//! queue and is queued without waiting (`Ctx::emit`), so a peer that does not
//! read can neither grow memory nor block any other connection.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures::stream::SplitSink;
use futures::{SinkExt, StreamExt};
use neo_protocol::{
    codes, gateway_ready_frame, parse_incoming, response_err, salvage_id, Incoming, RpcError,
    RpcRequest,
};
use tokio::sync::{mpsc, Semaphore};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::dispatch::{ConnState, ConnTask, Ctx};
use super::limits::{self, CLOSE_FLUSH_TIMEOUT, CLOSE_GRACE};
use crate::app::AppState;
use crate::auth::Identity;

type Sink = SplitSink<WebSocket, Message>;

pub(crate) async fn run(
    socket: WebSocket,
    identity: Identity,
    profile: Option<String>,
    app: AppState,
) {
    let mut changes = app.governance.changes();
    let Some(access) = app.governance.access(&identity.login).await else {
        return;
    };
    let _gauge = app.connections.enter();
    let cfg = app.ws.clone();
    let cancel = CancellationToken::new();
    let conn = Arc::new(ConnState::default());
    conn.set_replay_epoch(cfg.replay_epoch.clone());
    conn.set_role(access.role);
    if let Some(p) = profile {
        conn.set_default_profile(p);
    }
    let (tx, rx) = mpsc::channel::<String>(cfg.outbound_queue);
    let (spawn_tx, mut spawn_rx) = mpsc::channel::<ConnTask>(limits::SPAWN_QUEUE);
    let login = identity.login.clone();
    let ctx = Ctx::new(identity, tx, spawn_tx, cancel.clone(), conn.clone());
    let (sink, mut stream) = socket.split();

    let mut set: JoinSet<()> = JoinSet::new();
    set.spawn(writer(
        sink,
        rx,
        cancel.clone(),
        conn.clone(),
        cfg.write_timeout,
    ));

    let inflight = Arc::new(Semaphore::new(cfg.max_inflight));

    if ctx.emit(gateway_ready_frame(cfg.ready_payload())).is_ok() {
        loop {
            // Reap finished handler tasks so the set never grows.
            while set.try_join_next().is_some() {}

            let next = tokio::select! {
                _ = cancel.cancelled() => break,
                // Server shutdown: tell the client we are going away.
                _ = app.shutdown.cancelled() => {
                    conn.set_close_code(1001);
                    break;
                }
                Ok(()) = changes.changed() => {
                    if app.governance.access(&login).await == Some(access) {
                        continue;
                    }
                    conn.set_close_code(1008);
                    break;
                }
                // A handler hands a connection-scoped task to this loop,
                // which owns the JoinSet.
                Some(task) = spawn_rx.recv() => {
                    set.spawn(task);
                    continue;
                }
                r = timeout(cfg.idle_timeout, stream.next()) => r,
            };
            let msg = match next {
                Err(_) => {
                    conn.set_close_code(1001);
                    break;
                }
                Ok(None) => break,
                Ok(Some(Err(_))) => {
                    // Oversized message (max_message_size) or broken framing.
                    conn.set_close_code(1009);
                    break;
                }
                Ok(Some(Ok(m))) => m,
            };
            match msg {
                Message::Text(t) => {
                    handle_text(t.as_str(), &ctx, &app, &inflight, &mut set).await;
                }
                Message::Binary(_) => {
                    let e = RpcError::new(codes::INVALID_REQUEST, "binary frames not supported");
                    let _ = ctx.emit(response_err(None, e));
                }
                // Pings are answered by the protocol layer; any frame already
                // reset the idle timer above.
                Message::Ping(_) | Message::Pong(_) => {}
                Message::Close(_) => break,
            }
        }
    }

    conn.set_close_code(1000);
    cancel.cancel();
    // Give the writer a moment to flush the Close frame; handlers already
    // dropped their futures on `cancel`.
    let _ = timeout(CLOSE_GRACE, async {
        while set.join_next().await.is_some() {}
    })
    .await;
    set.shutdown().await;
}

async fn handle_text(
    text: &str,
    ctx: &Ctx,
    app: &AppState,
    inflight: &Arc<Semaphore>,
    set: &mut JoinSet<()>,
) {
    let req: RpcRequest = match parse_incoming(text) {
        Ok(Incoming::Request(r)) => r,
        // Answers to server-initiated requests (cards) go to the session layer.
        Ok(Incoming::Response { id, result, error }) => {
            crate::methods::client_response(
                &app.sessions,
                ctx,
                &id,
                result.as_ref(),
                error.is_some(),
            )
            .await;
            return;
        }
        Err(e) => {
            let _ = ctx.emit(response_err(salvage_id(text), e));
            return;
        }
    };
    let Ok(permit) = inflight.clone().try_acquire_owned() else {
        // Too many requests in flight: refuse instead of queueing unboundedly.
        if let Some(id) = req.id {
            let e = RpcError::new(codes::OVERLOADED, "too many requests in flight");
            let _ = ctx.emit(response_err(Some(id), e));
        }
        return;
    };
    let dispatcher = app.dispatcher.clone();
    let (ctx, response_queued) = ctx.for_request();
    let cancel = ctx.cancel.clone();
    set.spawn(async move {
        let _permit = permit;
        let out = ctx.clone();
        tokio::select! {
            _ = cancel.cancelled() => {}
            r = dispatcher.dispatch(ctx, req) => {
                if let Some(frame) = r {
                    let _ = out.emit(frame);
                }
                // Tasks spawned by the handler may now send their events.
                let _ = response_queued.send(());
            }
        }
    });
}

async fn writer(
    mut sink: Sink,
    mut rx: mpsc::Receiver<String>,
    cancel: CancellationToken,
    conn: Arc<ConnState>,
    write_timeout: Duration,
) {
    loop {
        let frame = tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            f = rx.recv() => match f {
                Some(f) => f,
                None => break,
            },
        };
        // Release the frame's bytes as soon as it leaves the queue: the byte
        // budget bounds the frames WAITING behind the head, not the one being
        // written (a slow link mid-way through one big frame is not an
        // overload; the write timeout catches a truly stalled reader).
        conn.release_bytes(frame.len());
        let send = timeout(write_timeout, sink.send(Message::text(frame)));
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            r = send => match r {
                Ok(Ok(())) => {}
                Ok(Err(_)) => break,
                Err(_) => {
                    // Peer stopped draining its socket.
                    conn.set_close_code(1013);
                    break;
                }
            },
        }
    }
    cancel.cancel();
    let code = conn.close_code().unwrap_or(1000);
    let close = Message::Close(Some(CloseFrame {
        code,
        reason: close_reason(code).into(),
    }));
    let _ = timeout(CLOSE_FLUSH_TIMEOUT, sink.send(close)).await;
    let _ = timeout(CLOSE_FLUSH_TIMEOUT, sink.close()).await;
}

/// Reason text of the Close frame for `code`: only 1008 and 1013 carry one.
fn close_reason(code: u16) -> &'static str {
    match code {
        1008 => super::CLOSE_REASON_ACCESS,
        1013 => super::CLOSE_REASON_OVERLOADED,
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::close_reason;

    #[test]
    fn a_reason_is_given_when_the_client_must_know() {
        assert_eq!(close_reason(1008), "access changed");
        assert_eq!(close_reason(1013), "overloaded");
        assert_eq!(close_reason(1000), "");
        assert_eq!(close_reason(1001), "");
    }
}
