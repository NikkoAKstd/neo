//! `computer.frame|control|input|close`: the screen the agent uses in a conversation, live, for the person who
//! follows it, and its mouse when they take it. `computer.apps|open|demo`: they open a program there themselves, and
//! show the agent a task. `computer.share|reply`: the other way round, a person's own computer
//! that serves their conversations (`neo computer share`).

use std::sync::Arc;

use neo_protocol::RpcError;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::{handler, invalid_params, opt_string, params_object, SessionLayer};
use crate::computer::{demo, Computers};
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
    d.register("computer.apps", handler(layer, apps));
    d.register("computer.open", handler(layer, open));
    d.register("computer.demo", handler(layer, demo));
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

/// `{session_id, seen?}` -> `{open, tag, size, pointer, windows, holder, mine, demo, image?}`: `image` (JPEG,
/// base64) only when the screen is not `seen` any more; `demo`: how many steps they have shown, while they do.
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
    c.demos.saw(&s.stored_id, &ctx.identity.login, &v);
    v["demo"] = json!(c.demos.count(&s.stored_id, &ctx.identity.login));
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
    let login = &ctx.identity.login;
    let was = c.demos.before(&s.stored_id, login);
    let id = format!("input-{}", s.runtime_id);
    let args = json!({"op": "act", "quick": true, "act": action});
    let done = c
        .desktop(&s.stored_id, &id, args, &ctx.cancel)
        .await
        .map_err(failed)?;
    if let Some(was) = was {
        c.demos.done(&s.stored_id, login, was, &action);
    }
    Ok(done)
}

/// `{}` -> `{apps: [{id, name, about}]}`: the programs of the desktop (none when it is off).
async fn apps(layer: Arc<SessionLayer>, ctx: Ctx, _params: Value) -> Result<Value, RpcError> {
    let Ok(c) = computers(&layer) else {
        return Ok(json!({"apps": []}));
    };
    // The same for every conversation, and asked before there is one: as a check of the server.
    let id = format!("apps-{}", ctx.emitter().conn_id());
    c.desktop("doctor", &id, json!({"op": "apps"}), &ctx.cancel)
        .await
        .map_err(failed)
}

/// `{session_id, app}`: the person opens a program of the desktop themselves, which they then hold.
async fn open(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let app = opt_string(&p, "app")?.ok_or_else(|| invalid_params("app is required"))?;
    let s = layer.resolve(&p).await?;
    let c = computers(&layer)?;
    let login = &ctx.identity.login;
    c.take(&s.stored_id, login).map_err(failed)?;
    let was = c.demos.before(&s.stored_id, login);
    let id = format!("open-{}", s.runtime_id);
    let args = json!({"op": "open", "app": app});
    let v = c
        .desktop(&s.stored_id, &id, args, &ctx.cancel)
        .await
        .map_err(failed)?;
    c.seen(&s.stored_id, login);
    if let Some(was) = was {
        let act = json!({"action": "open", "app": app});
        c.demos.done(&s.stored_id, login, was, &act);
    }
    c.demos.saw(&s.stored_id, login, &v);
    Ok(json!({"message": v["message"]}))
}

/// `{session_id, op}`: the person shows the agent a task. `start` (they take the mouse), `list` -> the steps, `tell`
/// with `goal` and `steps: [{n, hide}]` -> `{text}`: the message to send, `forget`.
async fn demo(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let op = opt_string(&p, "op")?.unwrap_or_default();
    let s = layer.resolve(&p).await?;
    let c = computers(&layer)?.clone();
    let (session, login) = (s.stored_id.clone(), ctx.identity.login.clone());
    let broken = |_| failed("the demonstration could not be read".into());
    match op.as_str() {
        "start" => {
            c.take(&session, &login).map_err(failed)?;
            c.demos.start(&session, &login);
            let id = format!("frame-{}", s.runtime_id);
            // What is on the screen already; nothing when no program is open yet.
            if let Ok(v) = c
                .desktop(&session, &id, json!({"op": "frame"}), &ctx.cancel)
                .await
            {
                c.demos.saw(&session, &login, &v);
            }
            Ok(json!({"demo": 0}))
        }
        "list" => tokio::task::spawn_blocking(move || c.demos.list(&session, &login))
            .await
            .map_err(broken)?
            .ok_or_else(|| failed("nothing was shown in this conversation".into())),
        "tell" => {
            let goal = opt_string(&p, "goal")?.unwrap_or_default();
            let kept: Vec<demo::Kept> = p
                .get("steps")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .ok_or_else(|| invalid_params("steps must be a list of {n, hide}"))?;
            let dir = c.data_dir();
            let text = tokio::task::spawn_blocking(move || {
                let told = c.demos.told(&session, &login, &goal, &kept)?;
                let mut text = told.text;
                for (i, jpeg) in told.sheets.iter().enumerate() {
                    let name = format!("demonstration-{}.jpg", i + 1);
                    let (kept, _) = crate::uploads::store_image(&dir, &name, jpeg, crate::auth::os_random)
                        .map_err(|_| "the pictures could not be kept".to_owned())?;
                    text.push_str(&format!(
                        "\n[Attached image: {name} — Examine it with the vision_analyze tool using image_url: {}{kept}]",
                        crate::uploads::UPLOAD_PREFIX
                    ));
                }
                Ok::<_, String>(text)
            })
            .await
            .map_err(broken)?
            .map_err(failed)?;
            Ok(json!({"text": text}))
        }
        "forget" => {
            c.demos.forget(&session, &login);
            Ok(json!({"demo": null}))
        }
        _ => Err(invalid_params("op must be start, list, tell or forget")),
    }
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
