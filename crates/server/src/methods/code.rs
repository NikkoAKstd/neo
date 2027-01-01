//! `code.*`: what the code screens ask (see [`crate::code`]). The session itself is opened by
//! `session.create {code: {repo, branch?, environment?}}`. Not upstream: an extension of this server.

use std::sync::Arc;

use neo_protocol::{codes, RpcError};
use neo_store::{CodeEnvironment, SessionId};
use serde_json::{json, Map, Value};

use super::{invalid_params, opt_bool, opt_string, params_object, SessionLayer};
use crate::code::forge::Forge;
use crate::code::{CodeMode, PullRequest, Start};
use crate::ws::Ctx;

/// A refusal said in full: these texts are written for the person.
fn refused(m: String) -> RpcError {
    RpcError::new(codes::INVALID_PARAMS, m)
}

fn mode(layer: &SessionLayer) -> Result<&Arc<CodeMode>, RpcError> {
    layer
        .code
        .get()
        .ok_or_else(|| invalid_params("the code mode is off on this server (code.enabled)"))
}

fn text(p: &Map<String, Value>, key: &'static str) -> Result<String, RpcError> {
    Ok(opt_string(p, key)?.unwrap_or_default().trim().to_owned())
}

impl SessionLayer {
    /// The choice of a new code session, checked. `login: None`: the terminal of the server.
    pub async fn code_start(
        &self,
        login: Option<&str>,
        profile: Option<&str>,
        repo: &str,
        branch: Option<&str>,
        environment: Option<&str>,
    ) -> Result<Start, RpcError> {
        let profile = self.choose_profile(profile)?.name;
        mode(self)?
            .start(login, &profile, repo, branch, environment)
            .await
            .map_err(refused)
    }

    /// The same for a pull request to review: `pull` as a person writes it, `repo` when it is only a number.
    pub async fn code_review_start(
        &self,
        login: Option<&str>,
        profile: Option<&str>,
        repo: &str,
        pull: &str,
        environment: Option<&str>,
    ) -> Result<Start, RpcError> {
        let profile = self.choose_profile(profile)?.name;
        let code = mode(self)?;
        let (repo, number) = code.pull_named(pull, repo).map_err(refused)?;
        code.start_review(login, &profile, &repo, number, environment)
            .await
            .map_err(refused)
    }

    pub(crate) async fn code_start_from(
        &self,
        ctx: &Ctx,
        profile: Option<&str>,
        choice: &Value,
    ) -> Result<Start, RpcError> {
        let c = params_object(choice)?;
        let some = |k| Ok::<_, RpcError>(Some(text(&c, k)?).filter(|s| !s.is_empty()));
        // `pull`: a pull request to review, by its address, `owner/name#12`, or its number in `repo`.
        let pull = match c.get("pull") {
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => some("pull")?,
        };
        if let Some(pull) = pull {
            return self
                .code_review_start(
                    Some(&ctx.identity.login),
                    profile,
                    &text(&c, "repo")?,
                    &pull,
                    some("environment")?.as_deref(),
                )
                .await;
        }
        self.code_start(
            Some(&ctx.identity.login),
            profile,
            &text(&c, "repo")?,
            some("branch")?.as_deref(),
            some("environment")?.as_deref(),
        )
        .await
    }

    /// Archiving a code session destroys its folder; `Err` when that would lose work and `discard`
    /// was not said. Nothing for any other session.
    pub async fn archive_code(&self, id: &str, discard: bool) -> Result<(), String> {
        let Some(code) = self.code.get() else {
            return Ok(());
        };
        if !matches!(self.store.code_session(id).await, Ok(Some(_))) {
            return Ok(());
        }
        if self.is_running(id) {
            return Err("this session is still working: stop it first".into());
        }
        code.close(id, discard).await
    }

    pub(crate) fn is_running(&self, stored: &str) -> bool {
        self.registry
            .running_turns()
            .iter()
            .any(|(s, _)| s.stored_id == stored)
    }
}

/// The forge a sign-in is for; GitHub when it is not said.
fn forge_of(params: &Value) -> Result<Forge, RpcError> {
    let name = text(&params_object(params)?, "forge")?;
    if name.is_empty() {
        return Ok(Forge::GitHub);
    }
    Forge::parse(&name).ok_or_else(|| invalid_params("forge: github or gitlab"))
}

async fn session_of(layer: &SessionLayer, p: &Map<String, Value>) -> Result<String, RpcError> {
    let s = layer.resolve(p).await?;
    match layer.store.code_session(&s.stored_id).await {
        Ok(Some(_)) => Ok(s.stored_id),
        _ => Err(invalid_params("this is not a code session")),
    }
}

/// `code.status`: for each forge, is there an access, whose, can one sign in.
pub(super) async fn status(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    _params: Value,
) -> Result<Value, RpcError> {
    let Some(code) = layer.code.get() else {
        return Ok(json!({"enabled": false}));
    };
    if let Some(g) = layer.governance.get() {
        if !g.may_use_code(&ctx.identity.login).await {
            return Ok(json!({"enabled": false}));
        }
    }
    Ok(code.overview(Some(&ctx.identity.login)).await)
}

/// `code.repos {query?}` -> `{repos}`.
pub(super) async fn repos(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let list = mode(&layer)?
        .repos(Some(&ctx.identity.login), &text(&p, "query")?)
        .await
        .map_err(refused)?;
    Ok(json!({"repos": list.iter().map(|r| r.json()).collect::<Vec<_>>()}))
}

/// `code.branches {repo, query?}` -> `{branches, default_branch, protected}`.
pub(super) async fn branches(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let (list, default) = mode(&layer)?
        .branches(
            Some(&ctx.identity.login),
            &text(&p, "repo")?,
            &text(&p, "query")?,
        )
        .await
        .map_err(refused)?;
    let names: Vec<&str> = list.iter().map(|b| b.0.as_str()).collect();
    let protected: Vec<&str> = list.iter().filter(|b| b.1).map(|b| b.0.as_str()).collect();
    Ok(json!({"branches": names, "default_branch": default, "protected": protected}))
}

/// Most sessions one list shows.
const LISTED: usize = 100;

/// `code.sessions` -> `{sessions}`: the open code sessions the caller may see, the last used first.
pub(super) async fn sessions(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    _params: Value,
) -> Result<Value, RpcError> {
    let rows = layer
        .store
        .code_sessions()
        .await
        .map_err(super::store_error)?;
    let mut out = Vec::new();
    for c in rows {
        if let Some(g) = layer.governance.get() {
            let role = ctx.state.role();
            if g.isolation()
                && !g
                    .can_access_session(&ctx.identity.login, role, &c.session_id)
                    .await
            {
                continue;
            }
        }
        let id = SessionId(c.session_id.clone());
        // Opened and never used, archived, or deleted: not in the list, like in the other ones.
        let Ok(s) = layer.store.get_session(&id).await else {
            continue;
        };
        if s.archived || layer.store.message_count(&id).await.unwrap_or(0) == 0 {
            continue;
        }
        out.push((
            s.updated_at,
            json!({
                "id": c.session_id,
                "title": s.title,
                "repo": c.repo,
                "base_branch": c.base_branch,
                "work_branch": c.work_branch,
                "state": c.state.as_str(),
                "pr_url": c.pr_url,
                "last_active": crate::clock::ms_to_secs(s.updated_at),
            }),
        ));
        if out.len() >= LISTED {
            break;
        }
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.0));
    Ok(json!({"sessions": out.into_iter().map(|r| r.1).collect::<Vec<_>>()}))
}

/// `code.environments {profile?}` -> `{environments}`.
pub(super) async fn environments(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let profile = layer
        .choose_profile(opt_string(&p, "profile")?.as_deref())?
        .name;
    let list = mode(&layer)?
        .environments(&profile)
        .await
        .map_err(refused)?;
    Ok(json!({"environments": list}))
}

/// `code.environment.save {profile?, id?, name, network?, variables?, secrets?, setup?}` -> `{environment}`.
/// `secrets`: `{NAME: "value" | null}` (`null`: the value it has stays; a name left out is forgotten); absent:
/// they do not change. The answer only has their names.
pub(super) async fn environment_save(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let profile = layer
        .choose_profile(opt_string(&p, "profile")?.as_deref())?
        .name;
    let variables = match p.get("variables") {
        None | Some(Value::Null) => Default::default(),
        Some(v) => serde_json::from_value(v.clone())
            .map_err(|_| invalid_params("variables: {NAME: \"text\"} expected"))?,
    };
    let secrets = match p.get("secrets") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            serde_json::from_value(v.clone())
                .map_err(|_| invalid_params("secrets: {NAME: \"text\" or null} expected"))?,
        ),
    };
    let e = CodeEnvironment {
        id: text(&p, "id")?,
        name: text(&p, "name")?,
        network: crate::code::network_from(p.get("network").unwrap_or(&Value::Null))
            .map_err(refused)?,
        variables,
        secrets: Default::default(),
        setup: opt_string(&p, "setup")?.unwrap_or_default(),
    };
    let saved = mode(&layer)?
        .save_environment(&profile, e, secrets)
        .await
        .map_err(refused)?;
    Ok(json!({"environment": saved}))
}

/// `code.environment.delete {profile?, id}` -> `{deleted}`: with what was installed in it.
pub(super) async fn environment_delete(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let profile = layer
        .choose_profile(opt_string(&p, "profile")?.as_deref())?
        .name;
    let gone = mode(&layer)?
        .delete_environment(&profile, &text(&p, "id")?)
        .await
        .map_err(refused)?;
    Ok(json!({"deleted": gone}))
}

/// `code.state {session_id, changes?}` -> `{code}`: see [`CodeMode::state`].
pub(super) async fn state(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = session_of(&layer, &p).await?;
    let v = mode(&layer)?
        .state(&id, opt_bool(&p, "changes")?)
        .await
        .map_err(refused)?;
    Ok(json!({"code": v}))
}

/// `code.prepare {session_id}` -> `{code}`: makes the folder again after a failure.
pub(super) async fn prepare(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = session_of(&layer, &p).await?;
    let code = mode(&layer)?;
    code.clone().ensure_whole(&id).await.map_err(refused)?;
    let v = code.state(&id, false).await.map_err(refused)?;
    Ok(json!({"code": v}))
}

/// `code.diff {session_id, path}` -> `{diff}`.
pub(super) async fn diff(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = session_of(&layer, &p).await?;
    let path = opt_string(&p, "path")?.unwrap_or_default();
    let d = mode(&layer)?.diff(&id, &path).await.map_err(refused)?;
    Ok(json!({"diff": d}))
}

/// The message of a commit asked by the person: refused while the agent is writing files.
fn commit_message(
    layer: &SessionLayer,
    id: &str,
    p: &Map<String, Value>,
) -> Result<Option<String>, RpcError> {
    let m = Some(text(p, "message")?).filter(|m| !m.is_empty());
    if m.is_some() && layer.is_running(id) {
        return Err(refused(
            "the agent is still working: wait for the end of its turn".into(),
        ));
    }
    Ok(m)
}

/// `code.push {session_id, message?}` -> `{result}`. `message`: first commit what is not.
pub(super) async fn push(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = session_of(&layer, &p).await?;
    let message = commit_message(&layer, &id, &p)?;
    let r = mode(&layer)?
        .push(&id, message.as_deref())
        .await
        .map_err(refused)?;
    Ok(json!({"result": r}))
}

/// `code.fetch {session_id}` -> `{result}`.
pub(super) async fn fetch(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = session_of(&layer, &p).await?;
    if layer.is_running(&id) {
        return Err(refused(
            "the agent is still working: wait for the end of its turn".into(),
        ));
    }
    let r = mode(&layer)?.fetch(&id).await.map_err(refused)?;
    Ok(json!({"result": r}))
}

/// `code.pull_request {session_id, title?, body?, draft?, message?}` -> `{url}`. Without a title:
/// the one of the session.
pub(super) async fn pull_request(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = session_of(&layer, &p).await?;
    let message = commit_message(&layer, &id, &p)?;
    let mut title = text(&p, "title")?;
    if title.is_empty() {
        title = layer
            .store
            .get_session(&SessionId(id.clone()))
            .await
            .ok()
            .and_then(|r| r.title)
            .unwrap_or_default();
    }
    let pr = PullRequest {
        title,
        body: text(&p, "body")?,
        draft: opt_bool(&p, "draft")?,
    };
    let url = mode(&layer)?
        .pull_request(&id, pr, message.as_deref())
        .await
        .map_err(refused)?;
    Ok(json!({"url": url}))
}

/// `code.watch {session_id, on, auto?}` -> `{code}`: follow the pull request of the session (see
/// [`crate::code::watch`]). `auto`: the agent pushes and answers without a card.
pub(super) async fn watch(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = session_of(&layer, &p).await?;
    let code = mode(&layer)?;
    let on = opt_bool(&p, "on")?;
    code.set_watch(&id, on, opt_bool(&p, "auto")?)
        .await
        .map_err(refused)?;
    if on {
        // The first look now: the screen shows the checks, or why they cannot be read.
        crate::code::watch::pass(&layer, &id).await;
    } else {
        crate::code::watch::forget_auto(&layer, &id);
    }
    let v = code.state(&id, false).await.map_err(refused)?;
    Ok(json!({"code": v}))
}

/// `code.pulls {repo}` -> `{pulls: [{number, title, author, draft}]}`: the open ones, the last active first.
pub(super) async fn pulls(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let repo = text(&p, "repo")?;
    let all = mode(&layer)?.pulls(Some(&ctx.identity.login), &repo).await;
    let all: Vec<Value> = all.map_err(refused)?.iter().map(|l| l.json()).collect();
    Ok(json!({"pulls": all}))
}

/// `code.review {session_id}` -> `{review}`: the draft of a review ([`crate::code::review`]).
pub(super) async fn review(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = session_of(&layer, &p).await?;
    let r = mode(&layer)?.review_of(&id).await.map_err(refused)?;
    let r = r.ok_or_else(|| refused("this session does not review a pull request".into()))?;
    Ok(json!({"review": crate::code::review::json_of(&r, true)}))
}

/// `{summary, comments: [{id, body}], removed: [id]}`: the draft as the person sees it.
type Edited = (String, Vec<(u32, String)>, Vec<u32>);

fn edited(p: &Map<String, Value>) -> Result<Edited, RpcError> {
    let list = |k: &str| {
        let l = p.get(k).and_then(Value::as_array);
        l.map(Vec::as_slice).unwrap_or_default()
    };
    let id = |v: &Value| v.as_u64().and_then(|n| u32::try_from(n).ok());
    let kept: Option<Vec<_>> = list("comments")
        .iter()
        .map(|c| Some((id(&c["id"])?, c["body"].as_str()?.to_owned())))
        .collect();
    let kept = kept.ok_or_else(|| invalid_params("comments: [{id, body}]"))?;
    let removed = list("removed").iter().filter_map(id).collect();
    Ok((text(p, "summary")?, kept, removed))
}

/// `code.review.save {session_id, summary, comments: [{id, body}], removed: [id]}` -> `{review}`.
pub(super) async fn review_save(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = session_of(&layer, &p).await?;
    let (summary, kept, removed) = edited(&p)?;
    let r = mode(&layer)?
        .edit_review(&id, &summary, &kept, &removed)
        .await
        .map_err(refused)?;
    Ok(json!({"review": crate::code::review::json_of(&r, true)}))
}

/// `code.review.send`, same parameters -> `{sent}`: posts these comments on the pull request, and only these,
/// from the account of the person.
pub(super) async fn review_send(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = session_of(&layer, &p).await?;
    let (summary, kept, removed) = edited(&p)?;
    let sent = mode(&layer)?
        .send_review(&id, &summary, &kept, &removed)
        .await
        .map_err(refused)?;
    Ok(json!({"sent": sent}))
}

/// `code.issues` -> `{enabled, hooks, interval_s, max_per_day, watches}`: the repositories whose labelled
/// issues open a session (see [`crate::code::issues`]), each with what became of its last issues.
pub(super) async fn issues(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    _params: Value,
) -> Result<Value, RpcError> {
    let Some(code) = layer.code.get() else {
        return Ok(json!({"enabled": false, "watches": []}));
    };
    code.issue_watches().await.map_err(refused)
}

/// `code.issues.save {repo, label?, branch?, environment?, auto?, profile?}` -> `{id}`: looks at a
/// repository, or changes how. The access to the forge is the caller's.
pub(super) async fn issues_save(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let profile = layer
        .choose_profile(opt_string(&p, "profile")?.as_deref())?
        .name;
    let choice = crate::code::issues::WatchChoice {
        repo: text(&p, "repo")?,
        label: text(&p, "label")?,
        branch: text(&p, "branch")?,
        environment: text(&p, "environment")?,
        auto: opt_bool(&p, "auto")?,
    };
    let w = mode(&layer)?
        .save_issue_watch(&ctx.identity.login, &profile, choice)
        .await
        .map_err(refused)?;
    Ok(json!({"id": w.id}))
}

/// `code.issues.delete {id}` -> `{deleted}`. The sessions already opened stay.
pub(super) async fn issues_delete(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let gone = layer
        .store
        .delete_issue_watch(&text(&p, "id")?)
        .await
        .map_err(super::store_error)?;
    Ok(json!({"deleted": gone}))
}

/// `code.issues.hook {id, open}` -> `{hook, secret?}`: the address the forge calls. `open` on an address
/// already open gives it a new secret.
pub(super) async fn issues_hook(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    mode(&layer)?
        .issue_hook(&text(&p, "id")?, opt_bool(&p, "open")?)
        .await
        .map_err(refused)
}

/// `code.sign_in {forge?}` -> `{user_code, url, interval, expires_in}`: the device flow.
pub(super) async fn sign_in(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    mode(&layer)?
        .sign_in(&ctx.identity.login, forge_of(&params)?)
        .await
        .map_err(refused)
}

/// `code.sign_in.poll {forge?}` -> `{done, account?}`.
pub(super) async fn sign_in_poll(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    mode(&layer)?
        .sign_in_poll(&ctx.identity.login, forge_of(&params)?)
        .await
        .map_err(refused)
}

/// `code.sign_out {forge?}` -> `{signed_out}`: forgets the caller's sign-in.
pub(super) async fn sign_out(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let gone = mode(&layer)?
        .sign_out(&ctx.identity.login, forge_of(&params)?)
        .map_err(refused)?;
    Ok(json!({"signed_out": gone}))
}
