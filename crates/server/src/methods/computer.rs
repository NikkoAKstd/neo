//! `computer.frame|control|input|close`: the screen the agent uses in a conversation, live, for the person who
//! follows it, and its mouse when they take it. `computer.share|reply`: the other way round, a person's own computer
//! that serves their conversations (`neo computer share`).

use std::sync::Arc;

use neo_protocol::RpcError;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::{handler, invalid_params, opt_string, params_object, SessionLayer};
use crate::computer::Computers;
use crate::ws::Ctx;

/// No such screen, or it refused.
const FAILED: i64 = 5030;
/// The person must take the control first.
const NOT_HELD: i64 = 4030;

pub(super) fn register(d: &mut crate::ws::Dispatcher, layer: &Arc<SessionLayer>) {
    d.register("computer.frame", handler(layer, frame));
    d.register("computer.control", handler(layer, control));
    d.register("computer.input", handler(layer, input));
    d.register("computer.close", handler(layer, close));
    d.register("computer.share", handler(layer, share));
    d.register("computer.reply", handler(layer, reply));
}

fn computers(layer: &SessionLayer) -> Result<&Arc<Computers>, RpcError> {
    layer
        .computers
        .get()
        .filter(|c| c.has_desktop())
        .ok_or_else(|| RpcError::new(FAILED, "no screen: computer.desktop.enabled is off"))
}

fn failed(m: String) -> RpcError {
    RpcError::new(FAILED, m)
}

/// `{session_id, seen?}` -> `{open, tag, size, pointer, windows, holder, mine, image?}`: `image` (JPEG, base64) only
/// when the screen is not `seen` any more.
async fn frame(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let seen = opt_string(&p, "seen")?;
    let s = layer.resolve(&p).await?;
    // A client may ask before it knows whether there is a screen.
    let Ok(c) = computers(&layer) else {
        return Ok(json!({"open": false}));
    };
    c.seen(&s.stored_id, &ctx.identity.login);
    let id = format!("frame-{}", s.runtime_id);
    let args = json!({"op": "frame", "seen": seen});
    let mut v = c
        .desktop(&s.stored_id, &id, args, &ctx.cancel)
        .await
        .map_err(failed)?;
    let holder = c.holder(&s.stored_id);
    v["mine"] = json!(holder.as_deref() == Some(ctx.identity.login.as_str()));
    v["holder"] = json!(holder);
    Ok(v)
}

/// `{session_id, take}`: the person takes the mouse and the keyboard, or gives them back.
async fn control(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let take = p
        .get("take")
        .and_then(Value::as_bool)
        .ok_or_else(|| invalid_params("take must be a boolean"))?;
    let s = layer.resolve(&p).await?;
    let c = computers(&layer)?;
    if take {
        c.take(&s.stored_id, &ctx.identity.login).map_err(failed)?;
    } else {
        c.release(&s.stored_id);
    }
    Ok(json!({"holder": c.holder(&s.stored_id)}))
}

/// `{session_id, action}`: a click, a key or a text of the person, who has the control.
async fn input(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let action = p
        .get("action")
        .filter(|a| a.is_object())
        .cloned()
        .ok_or_else(|| invalid_params("action must be an object"))?;
    let s = layer.resolve(&p).await?;
    let c = computers(&layer)?;
    if c.holder(&s.stored_id).as_deref() != Some(ctx.identity.login.as_str()) {
        return Err(RpcError::new(
            NOT_HELD,
            "take the control of the screen first",
        ));
    }
    c.seen(&s.stored_id, &ctx.identity.login);
    let id = format!("input-{}", s.runtime_id);
    let args = json!({"op": "act", "quick": true, "act": action});
    c.desktop(&s.stored_id, &id, args, &ctx.cancel)
        .await
        .map_err(failed)
}

/// `{session_id}`: closes the desktop and everything open in it.
async fn close(layer: Arc<SessionLayer>, _ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let c = computers(&layer)?;
    c.release(&s.stored_id);
    let id = format!("close-{}", s.runtime_id);
    let args = json!({"op": "close"});
    // Whatever happens to the connection: what the person stops is stopped.
    c.desktop(&s.stored_id, &id, args, &CancellationToken::new())
        .await
        .map_err(failed)
}

/// `{name}` -> `{name}`: the computer at the other end of this connection serves the conversations of its login, until
/// the connection closes. It then gets `computer.request` events, and `computer.stop` for one it must give up.
async fn share(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let name = opt_string(&p, "name")?.unwrap_or_default();
    let c = layer
        .computers
        .get()
        .filter(|c| c.may_share())
        .ok_or_else(|| {
            RpcError::new(
                FAILED,
                "this server does not take shared computers: its administrator turns computer.share.enabled on",
            )
        })?;
    let lending = c
        .shares
        .open(&ctx.identity.login, &name, ctx.emitter())
        .map_err(failed)?;
    let name = lending.name();
    let gone = ctx.cancel.clone();
    ctx.spawn(Box::pin(async move {
        let _lending = lending;
        gone.cancelled().await;
    }))
    .map_err(|_| failed("too much is asked on this connection".into()))?;
    Ok(json!({"name": name}))
}

/// `{id, result}` or `{id, error}`: what a shared computer answers to a request.
async fn reply(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = p
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid_params("id must be a number"))?;
    let answer = match (opt_string(&p, "error")?, p.get("result")) {
        (Some(e), _) => Err(e),
        (None, Some(v)) if v.is_object() => Ok(v.clone()),
        _ => return Err(invalid_params("result or error is required")),
    };
    let taken = layer.computers.get().is_some_and(|c| {
        c.shares
            .answer(&ctx.identity.login, ctx.emitter().conn_id(), id, answer)
    });
    Ok(json!({"taken": taken}))
}
