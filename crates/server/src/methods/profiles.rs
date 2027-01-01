//! RPC `profiles.list`, `profiles.create`, `profiles.describe`, `profiles.configure`,
//! `profiles.get_asset` et `profiles.set_asset` : ce que l'écran « Bots » de hermes-conduit appelle
//! (`HermesClient.swift`), avec les formes de `tui_gateway/methods_profiles.py` de l'upstream.
//!
//! Sans `profiles.list`, l'app passe en « gateway non pris en charge » et n'affiche aucun bot ;
//! sans `profiles.create`, elle ne peut pas créer de bot. Voir `docs/fr/contributing/contract/bot-profiles.md`.
//!
//! Écarts assumés : `path` est relatif (jamais le chemin de l'hôte) ; `bot_mode_protocol` est faux
//! (le serveur n'injecte pas le protocole de messagerie des bots : l'app l'ajoute à `SOUL.md`) ;
//! toolsets et serveurs MCP ne sont pas par profil (listes vides, sections `applied: false`) ;
//! `clone_all`, `clone_channels`, `no_skills`, `sync_imports` sont acceptés et listés en `warnings`.

use std::sync::Arc;

use base64::Engine as _;
use neo_extensions::skills::SkillSource;
use neo_protocol::RpcError;
use neo_store::profiles::{NewProfile, ProfileInfo, RegistryError};
use neo_store::{ArchivedFilter, SessionOrder, SessionQuery, SessionSummary, SourceFilter};
use serde_json::{json, Map, Value};

use super::{params_object, permissions_json, SessionLayer};
use crate::ws::Ctx;

/// Codes d'erreur de l'upstream.
const NAME_REQUIRED: i64 = 4061;
const CREATE_REFUSED: i64 = 4062;
const NAME_REQUIRED_PROFILE: i64 = 4063;
const NOT_FOUND: i64 = 4064;
const UNKNOWN_ASSET: i64 = 4066;
const DATA_REQUIRED: i64 = 4067;
const BAD_BASE64: i64 = 4068;
const ASSET_TOO_LARGE: i64 = 4069;
const BAD_IMAGE: i64 = 4070;
const INTERNAL_LIST: i64 = 5061;
const INTERNAL_CREATE: i64 = 5062;

/// Titre de la conversation canonique d'un bot.
const BOT_CHAT_TITLE: &str = "Bot Chat";

use crate::clock::ms_to_secs as secs;

/// Booléen d'un paramètre : vrai pour `true`, `1`, `"true"`, `"yes"`, `"on"`.
fn truthy(v: Option<&Value>, default: bool) -> bool {
    match v {
        None | Some(Value::Null) => default,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().is_some_and(|n| n != 0),
        Some(Value::String(s)) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Some(_) => default,
    }
}

fn text(p: &Map<String, Value>, key: &str) -> String {
    p.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

/// Une erreur que le client relit : `data.type` et `data.message_parts` (forme de l'upstream).
fn refusal(code: i64, kind: &str, message: String) -> RpcError {
    let mut e = RpcError::new(code, message.clone());
    e.data = Some(json!({"type": kind, "message_parts": [message]}));
    e
}

fn registry_refusal(e: &RegistryError) -> RpcError {
    let kind = match e {
        RegistryError::Exists(_) => "FileExistsError",
        RegistryError::NotFound(_) => "FileNotFoundError",
        _ => "ValueError",
    };
    refusal(CREATE_REFUSED, kind, e.to_string())
}

fn model_names(layer: &SessionLayer) -> Vec<String> {
    layer.mcfg().effective_models().into_keys().collect()
}

/// Le modèle déclaré qui sert l'identifiant `model` chez un provider : l'app envoie
/// `provider` + `model` (identifiant du fournisseur), le profil retient le NOM déclaré.
fn declared_model(layer: &SessionLayer, model: &str, provider: &str) -> Option<String> {
    let models = layer.mcfg().effective_models();
    let same = |m: &&(String, neo_store::config::ModelEntry)| m.1.model == model;
    let all: Vec<(String, neo_store::config::ModelEntry)> = models.into_iter().collect();
    let exact = all
        .iter()
        .filter(same)
        .find(|(_, m)| !provider.is_empty() && m.provider == provider);
    exact
        .or_else(|| all.iter().find(|(_, m)| m.model == model))
        .map(|(n, _)| n.clone())
}

/// `(identifiant du modèle, fournisseur)` effectifs du profil.
fn effective_model(layer: &SessionLayer, info: &ProfileInfo) -> (Option<String>, Option<String>) {
    layer
        .root_config
        .resolve_model(info.default_model.as_deref())
        .or_else(|_| layer.root_config.resolve_model(None))
        .map_or((None, None), |m| {
            (Some(m.model_id), Some("custom".to_string()))
        })
}

/// Dernière session et conversation canonique (« Bot Chat ») du profil, lues dans la base.
async fn session_fields(layer: &SessionLayer, profile: &str) -> (Value, Value) {
    let page = layer
        .store
        .session_page_for_profile(
            SessionQuery {
                limit: 50,
                offset: 0,
                min_messages: 0,
                archived: ArchivedFilter::Exclude,
                order: SessionOrder::Recent,
            },
            &SourceFilter {
                include: vec![],
                exclude: vec!["cron".into()],
                owner: None,
            },
            Some(profile),
        )
        .await;
    let Ok(page) = page else {
        return (Value::Null, Value::Null);
    };
    let last = page
        .rows
        .iter()
        .find(|s| s.message_count > 0)
        .map(session_row);
    // The « Bot Chat » is a HIDDEN session (hermex keeps one per bot), so the page above never holds
    // it: it is looked up by its title, hidden ones included.
    let canonical = layer
        .store
        .sessions_titled(Some(profile), BOT_CHAT_TITLE, true, 1)
        .await
        .ok()
        .and_then(|rows| rows.into_iter().next())
        .map(|s| {
            json!({
                "id": s.id.0, "resolved_id": s.id.0,
                "title": s.title.clone().unwrap_or_default(),
                "root_title": s.title.clone().unwrap_or_default(),
                "preview": s.preview,
                "started_at": secs(s.created_at),
                "last_active": secs(s.updated_at),
                "message_count": s.message_count,
                "live_message_count": s.message_count,
            })
        });
    (
        last.unwrap_or(Value::Null),
        canonical.unwrap_or(Value::Null),
    )
}

fn session_row(s: &SessionSummary) -> Value {
    json!({
        "id": s.id.0,
        "title": s.title.clone().unwrap_or_default(),
        "preview": s.preview,
        "started_at": secs(s.created_at),
        "last_active": secs(s.updated_at),
        "message_count": s.message_count,
    })
}

fn skills_enabled_count(layer: &SessionLayer, profile: &str) -> usize {
    layer
        .extensions
        .as_ref()
        .map_or(0, |e| e.enabled_catalog(profile).skills().len())
}

/// `profiles.list`
pub(super) async fn list(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let include_sessions = truthy(p.get("include_sessions"), true);
    let registry = layer.profiles.clone();
    let infos = tokio::task::spawn_blocking(move || registry.list())
        .await
        .map_err(|_| RpcError::new(INTERNAL_LIST, "cannot list profiles"))?;
    let mut rows = Vec::with_capacity(infos.len());
    for info in &infos {
        if let Some(g) = layer.governance.get() {
            if !g.may_use_agent(&ctx.identity.login, &info.name).await {
                continue;
            }
        }
        let (model, provider) = effective_model(&layer, info);
        let mut row = json!({
            "name": info.name,
            // Never the host's path.
            "path": format!("profiles/{}", info.name),
            "is_default": info.is_default,
            "model": model,
            "provider": provider,
            "description": info.meta.description,
            "display_name": info.meta.display_name,
            "skill_count": skills_enabled_count(&layer, &info.name),
            "previous_names": info.meta.previous_names,
            // Always present, possibly empty: it tells the client the writes are compare-and-swap.
            "ui_meta_revisions": info.meta.ui_meta_revisions,
            "has_avatar": layer.profiles.has_avatar(&info.name),
        });
        if include_sessions {
            let (last, canonical) = session_fields(&layer, &info.name).await;
            row["last_session"] = last;
            row["worker_session"] = Value::Null;
            row["canonical_session"] = canonical;
        }
        if info.meta.ui_meta.as_object().is_some_and(|m| !m.is_empty()) {
            row["ui_meta"] = info.meta.ui_meta.clone();
        }
        rows.push(row);
    }
    Ok(json!({"profiles": rows, "bot_mode_protocol": false, "install_id": ""}))
}

/// `profiles.create`
pub(super) async fn create(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let name = text(&p, "name");
    if name.is_empty() {
        return Err(refusal(
            NAME_REQUIRED,
            "ValueError",
            "profile name cannot be empty".into(),
        ));
    }
    let mut warnings: Vec<String> = Vec::new();
    for key in ["clone_all", "clone_channels", "no_skills", "sync_imports"] {
        if truthy(p.get(key), false) {
            warnings.push(format!("option not supported, ignored: {key}"));
        }
    }
    // `clone_from`: the source's persona, model and description seed the new profile.
    let clone_from = text(&p, "clone_from");
    let source = if clone_from.is_empty() {
        None
    } else {
        Some(
            layer
                .profiles
                .get(&clone_from)
                .map_err(|e| registry_refusal(&e))?,
        )
    };
    let mut soul = p
        .get("soul")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let mut description = Some(text(&p, "description")).filter(|d| !d.is_empty());
    let mut default_model = None;
    if let Some(src) = &source {
        soul = soul.or_else(|| layer.profiles.soul(&src.name));
        description =
            description.or_else(|| Some(src.meta.description.clone()).filter(|d| !d.is_empty()));
        default_model = src.default_model.clone();
    }
    // The gateway pins a model only with both a model and a provider; one alone inherits.
    let (model, provider) = (text(&p, "model"), text(&p, "provider"));
    let mut model_set = true;
    if !model.is_empty() && !provider.is_empty() {
        match declared_model(&layer, &model, &provider) {
            Some(alias) => default_model = Some(alias),
            None => {
                model_set = false;
                warnings.push("the model is not declared in the server configuration; the profile inherits the default".into());
            }
        }
    }
    let soul_written = soul.is_some();
    let new = NewProfile {
        name,
        display_name: None,
        description,
        soul,
        default_model,
        // Written by the person using the app.
        description_auto: false,
    };
    let known = model_names(&layer);
    let registry = layer.profiles.clone();
    let created = tokio::task::spawn_blocking(move || registry.create(new, &known))
        .await
        .map_err(|_| {
            refusal(
                INTERNAL_CREATE,
                "RuntimeError",
                "the profile may not have been created".into(),
            )
        })?
        .map_err(|e| match &e {
            RegistryError::Io(_) => refusal(INTERNAL_CREATE, "OSError", e.to_string()),
            _ => registry_refusal(&e),
        })?;
    // A clone of a restricted bot stays restricted. If the permissions cannot be copied, the
    // clone is not kept (it would have fewer restrictions than its source).
    if let Some(src) = &source {
        let (reg, from, to, cfg) = (
            layer.profiles.clone(),
            src.name.clone(),
            created.name.clone(),
            layer.root_config.clone(),
        );
        let copied = tokio::task::spawn_blocking(move || reg.copy_policy(&from, &to, &cfg))
            .await
            .map_err(|_| {
                refusal(
                    INTERNAL_CREATE,
                    "RuntimeError",
                    "permissions not copied".into(),
                )
            })?;
        if let Err(e) = copied {
            let (reg, to) = (layer.profiles.clone(), created.name.clone());
            let _ = tokio::task::spawn_blocking(move || reg.delete(&to)).await;
            return Err(registry_refusal(&e));
        }
    }
    Ok(json!({
        "ok": true,
        "name": created.name,
        "path": format!("profiles/{}", created.name),
        "soul_written": soul_written,
        "model_set": model_set,
        "mirrored": [],
        "warnings": warnings,
    }))
}

fn profile_param(p: &Map<String, Value>, layer: &SessionLayer) -> Result<ProfileInfo, RpcError> {
    let name = text(p, "name");
    if name.is_empty() {
        return Err(RpcError::new(NAME_REQUIRED_PROFILE, "name required"));
    }
    layer.profiles.get(&name).map_err(|_| {
        RpcError::new(
            NOT_FOUND,
            format!("profile '{}' not found", crate::rest::echo(&name)),
        )
    })
}

/// `profiles.describe`
pub(super) async fn describe(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let info = profile_param(&p, &layer)?;
    let soul = layer.profiles.soul(&info.name).unwrap_or_default();
    let skills: Vec<Value> = match &layer.extensions {
        Some(ext) => ext
            .skill_rows(Some(&info.name))
            .await
            .into_iter()
            .map(|r| json!({"name": r.name, "enabled": r.enabled}))
            .collect(),
        None => Vec::new(),
    };
    // The profile's OWN pin: empty without one.
    let (provider, default) = match info
        .default_model
        .as_deref()
        .and_then(|m| layer.root_config.resolve_model(Some(m)).ok())
    {
        Some(m) => ("custom".to_string(), m.model_id),
        None => (String::new(), String::new()),
    };
    let mut out = json!({
        "name": info.name,
        "description": info.meta.description,
        "soul": soul,
        "model": {"provider": provider, "default": default},
        "skills": skills,
        "toolsets": [],
        "toolsets_pinned": false,
        "mcp_servers": [],
        "approval_mode": effective_mode(&layer, &info.name),
    });
    // What this bot may do, only when it has permissions of its own (the other profiles answer
    // exactly as before).
    out["permissions"] = permissions_view(&layer, &info.name);
    if out["permissions"].is_null() {
        out.as_object_mut().map(|m| m.remove("permissions"));
    }
    Ok(out)
}

/// The approval mode a new session of the profile gets (`approvals.mode` of the global config for
/// `default` and for a profile without override; the strictest one when the override is refused).
fn effective_mode(layer: &SessionLayer, profile: &str) -> String {
    match layer.policy_for_new_session(profile) {
        Some(p) => p.approvals.mode.as_str().to_owned(),
        None => layer.interaction.policy().mode.as_str().to_owned(),
    }
}

/// `permissions` of `profiles.describe`: `null` without an override; else the effective policy
/// (modes, root names, never a path), the override as written (root names and modes only), and, when
/// the override is refused, the reason.
fn permissions_view(layer: &SessionLayer, profile: &str) -> Value {
    let doc = match layer.profiles.policy_doc(profile) {
        Ok(None) => return Value::Null,
        Ok(Some(d)) => d,
        Err(e) => return json!({"overridden": true, "refused": e.to_string()}),
    };
    let mut written = doc.to_config_entries();
    if let Some(Value::Object(t)) = written.get_mut("tools") {
        if let Some(Value::Array(roots)) = t.get_mut("roots") {
            for r in roots {
                if let Value::Object(m) = r {
                    m.remove("path");
                }
            }
        }
    }
    match layer.resolve_policy(profile) {
        Ok(Some(eff)) => json!({
            "overridden": true,
            "override": written,
            "effective": permissions_json(&eff),
        }),
        Ok(None) => Value::Null,
        Err(e) => json!({"overridden": true, "override": written, "refused": e.message}),
    }
}

/// `profiles.configure`: sections independent, `applied` reports each.
pub(super) async fn configure(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let info = profile_param(&p, &layer)?;
    let name = info.name.clone();
    let registry = layer.profiles.clone();
    let mut applied = Map::new();

    if let Some(Value::Object(incoming)) = p.get("ui_meta") {
        applied.insert("ui_meta".into(), json!(false));
        let (reg, n, inc, exp) = (
            registry.clone(),
            name.clone(),
            incoming.clone(),
            p.get("ui_meta_expected_revisions").cloned(),
        );
        let outcome =
            tokio::task::spawn_blocking(move || reg.configure_ui_meta(&n, &inc, exp.as_ref()))
                .await;
        if let Ok(Ok(o)) = outcome {
            applied.insert("ui_meta".into(), json!(o.applied));
            applied.insert("ui_meta_revisions".into(), json!(o.revisions));
            if !o.conflicts.is_empty() {
                let conflicts: Map<String, Value> = o
                    .conflicts
                    .iter()
                    .map(|(k, (wanted, actual))| {
                        (k.clone(), json!({"expected": wanted, "actual": actual}))
                    })
                    .collect();
                applied.insert("ui_meta_conflicts".into(), Value::Object(conflicts));
            }
        }
    }
    if let Some(soul) = p.get("soul").and_then(Value::as_str) {
        let (reg, n, s) = (registry.clone(), name.clone(), soul.to_string());
        let ok = tokio::task::spawn_blocking(move || reg.set_soul(&n, &s).is_ok())
            .await
            .unwrap_or(false);
        applied.insert("soul".into(), json!(ok));
    }
    if let Some(description) = p.get("description").and_then(Value::as_str) {
        let (reg, n, d) = (registry.clone(), name.clone(), description.to_string());
        let ok = tokio::task::spawn_blocking(move || reg.set_description(&n, &d).is_ok())
            .await
            .unwrap_or(false);
        applied.insert("description".into(), json!(ok));
    }
    let (model, provider) = (text(&p, "model"), text(&p, "provider"));
    if !model.is_empty() && !provider.is_empty() {
        let alias = declared_model(&layer, &model, &provider);
        let known = model_names(&layer);
        let (reg, n) = (registry.clone(), name.clone());
        let ok = match alias {
            Some(a) => tokio::task::spawn_blocking(move || {
                reg.set_default_model(&n, Some(&a), &known).is_ok()
            })
            .await
            .unwrap_or(false),
            None => false,
        };
        applied.insert("model".into(), json!(ok));
    }
    if let Some(Value::Array(disabled)) = p.get("disabled_skills") {
        let disabled: Vec<String> = disabled
            .iter()
            .filter_map(|v| v.as_str().map(str::to_lowercase))
            .collect();
        let mut ok = true;
        if let Some(ext) = &layer.extensions {
            for row in ext.skill_rows(Some(&name)).await {
                let want = !disabled.contains(&row.name.to_lowercase());
                if want != row.enabled {
                    ok &= ext
                        .set_skill_enabled(&row.name, want, Some(&name))
                        .await
                        .unwrap_or(false);
                }
            }
        }
        applied.insert("disabled_skills".into(), json!(ok));
    }
    // The permissions of the bot (`approvals`, `tools.roots|network|packages`, `models.allowed`), `null` clears them.
    // Validated against the global configuration BEFORE anything is written: a section that would
    // loosen it is refused with the reason (`permissions_error`), nothing changes. Only the app
    // (authenticated) reaches this; the agent has no tool that does.
    let mut permissions_error: Option<String> = None;
    if let Some(v) = p.get("permissions") {
        let doc = if v.is_null() {
            Ok(None)
        } else {
            neo_store::profile_policy::ProfilePolicyDoc::from_json(v)
                .map(Some)
                .map_err(|e| e.to_string())
        };
        let outcome = match doc {
            Ok(doc) => {
                let (reg, n, cfg) = (registry.clone(), name.clone(), layer.root_config.clone());
                tokio::task::spawn_blocking(move || {
                    reg.set_policy(&n, doc.as_ref(), &cfg)
                        .map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|_| Err("the permissions could not be written".to_owned()))
            }
            Err(e) => Err(e),
        };
        match outcome {
            Ok(()) => {
                applied.insert("permissions".into(), json!(true));
            }
            Err(e) => {
                applied.insert("permissions".into(), json!(false));
                permissions_error = Some(e);
            }
        }
    }
    // Not per profile here: reported as not applied rather than silently dropped.
    for key in ["enabled_toolsets", "enabled_mcp_servers"] {
        if p.get(key).is_some_and(Value::is_array) {
            applied.insert(key.into(), json!(false));
        }
    }
    let ok = applied.values().filter_map(Value::as_bool).all(|b| b);
    let mut out = json!({"ok": ok, "applied": applied});
    if let Some(e) = permissions_error {
        out["permissions_error"] = json!(e);
    }
    Ok(out)
}

fn asset_name(p: &Map<String, Value>) -> String {
    let a = text(p, "asset").to_lowercase();
    if a.is_empty() {
        "avatar".into()
    } else {
        a
    }
}

/// `profiles.set_asset`: the avatar (PNG, JPEG or WebP, 2 MB at most), as a data URL or base64.
pub(super) async fn set_asset(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    if text(&p, "name").is_empty() {
        return Err(RpcError::new(NAME_REQUIRED_PROFILE, "name required"));
    }
    let asset = asset_name(&p);
    if asset != "avatar" {
        return Err(RpcError::new(
            UNKNOWN_ASSET,
            format!(
                "unknown asset '{}' (supported: avatar)",
                crate::rest::echo(&asset)
            ),
        ));
    }
    let info = profile_param(&p, &layer)?;
    let registry = layer.profiles.clone();
    let name = info.name;
    if truthy(p.get("clear"), false) {
        let removed = tokio::task::spawn_blocking(move || registry.clear_avatar(&name))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(false);
        return Ok(json!({"ok": true, "asset": "avatar", "size": 0, "removed": removed}));
    }
    let data = text(&p, "data");
    if data.is_empty() {
        return Err(RpcError::new(
            DATA_REQUIRED,
            "data required (data URL or base64)",
        ));
    }
    let payload = data
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))
        .map_or(data.as_str(), |(_, b)| b);
    let blob = base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .map_err(|_| RpcError::new(BAD_BASE64, "data is not valid base64"))?;
    let size = tokio::task::spawn_blocking(move || registry.set_avatar(&name, &blob))
        .await
        .map_err(|_| RpcError::new(BAD_IMAGE, "cannot store the asset"))?
        .map_err(|e| match &e {
            RegistryError::Invalid(m) if m.starts_with("asset too large") => {
                RpcError::new(ASSET_TOO_LARGE, m.clone())
            }
            RegistryError::Invalid(m) => RpcError::new(BAD_IMAGE, m.clone()),
            other => RpcError::new(BAD_IMAGE, other.to_string()),
        })?;
    Ok(json!({"ok": true, "asset": "avatar", "size": size}))
}

/// `profiles.get_asset`: the avatar as a data URL; absent is `found: false`, not an error.
pub(super) async fn get_asset(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let info = profile_param(&p, &layer)?;
    if asset_name(&p) != "avatar" {
        return Ok(json!({"found": false}));
    }
    let registry = layer.profiles.clone();
    let name = info.name;
    let found = tokio::task::spawn_blocking(move || registry.avatar(&name))
        .await
        .ok()
        .flatten();
    Ok(match found {
        Some((mime, blob)) => json!({
            "found": true,
            "mime": mime,
            "size": blob.len(),
            "data": format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&blob)),
        }),
        None => json!({"found": false}),
    })
}
