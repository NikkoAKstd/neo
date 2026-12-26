//! `artifact` : les livrables autonomes de la conversation (un document, une page HTML, une image SVG, un
//! fichier de code), gardés à part du fil, versionnés et affichés par la WebUI dans leur propre panneau.
//!
//! Une action par appel : `create`, `update` (contenu entier), `edit` (remplacer un passage exact), `read`,
//! `list` (ceux de la conversation). Il n'écrit que dans la base du serveur, jamais dans un dossier de l'hôte :
//! il ne demande pas d'accord. Le contenu est une donnée ; la WebUI affiche le HTML dans un cadre isolé
//! (sans accès à la page ni au réseau).

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use neo_store::{
    Artifact, ArtifactQuery, NewArtifact, SessionId, Store, StoreError, ARTIFACT_KINDS,
    MAX_ARTIFACT_BYTES,
};
use serde_json::{json, Value};

pub const TOOL_NAME: &str = "artifact";

/// Plus d'artefacts listés par `list`.
const LIST_LIMIT: u32 = 100;

pub struct ArtifactTool {
    store: Store,
}

impl ArtifactTool {
    pub fn new(store: Store) -> ArtifactTool {
        ArtifactTool { store }
    }
}

fn s<'a>(args: &'a Value, k: &str) -> Option<&'a str> {
    args.get(k).and_then(Value::as_str)
}

fn need<'a>(args: &'a Value, k: &str) -> Result<&'a str, String> {
    s(args, k).ok_or_else(|| format!("`{k}` is required for this action"))
}

pub(super) fn failure(e: StoreError) -> String {
    match e {
        StoreError::TooLarge { size, max } => {
            format!("the content is too large ({size} bytes, max {max})")
        }
        StoreError::InvalidContent(m) => m,
        StoreError::NotFound(_) => "no artifact with this id".into(),
        _ => "the artifact store is unavailable".into(),
    }
}

/// Publie dans les artefacts de la session une vidéo ou une image que l'outil vient d'écrire dans
/// l'espace de travail : l'artefact RENVOIE au fichier (`app_path`), il ne le copie pas. Au mieux : un
/// échec ne fait pas échouer la génération (le fichier est déjà écrit), il rend `None`. Rend le résumé
/// à joindre au résultat de l'outil, que la WebUI lit pour afficher la carte.
pub(crate) async fn publish_media(
    store: &Store,
    session_id: &str,
    kind: &str,
    title: &str,
    app_path: &str,
) -> Option<Value> {
    let sid = SessionId(session_id.to_owned());
    let rec = store.get_session(&sid).await.ok()?;
    let owner = store.session_owner(&sid).await.unwrap_or(None);
    let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let title: String = title.chars().take(80).collect();
    let cwd = rec.cwd.clone();
    let a = store
        .artifact_create(NewArtifact {
            profile: rec.profile,
            owner,
            session_id: Some(session_id.to_owned()),
            title: if title.is_empty() {
                kind.to_owned()
            } else {
                title
            },
            kind: kind.to_owned(),
            language: String::new(),
            content: app_path.to_owned(),
        })
        .await
        .ok()?;
    let a = into_project_of(store, a, cwd.as_deref()).await;
    Some(summary(&a))
}

/// Une session qui travaille dans un dossier d'un projet y range ses artefacts : l'artefact est rattaché à ce
/// projet (la personne peut le détacher ou le déplacer ensuite). Sans projet correspondant, rien ne change.
async fn into_project_of(store: &Store, a: Artifact, cwd: Option<&str>) -> Artifact {
    let Some(cwd) = cwd.filter(|c| c.starts_with('/')) else {
        return a;
    };
    let Ok(projects) = store.list_projects_visible(&a.profile).await else {
        return a;
    };
    let Some(p) = projects
        .iter()
        .find(|p| p.folders.iter().any(|f| neo_store::folder_contains(f, cwd)))
    else {
        return a;
    };
    store
        .artifact_place(
            &a.id,
            neo_store::ArtifactPlacement {
                folder_id: None,
                project_id: Some(Some(p.id.clone())),
            },
        )
        .await
        .unwrap_or(a)
}

/// Ce que le modèle (et la WebUI, qui lit le résultat) reçoit après une écriture.
fn summary(a: &Artifact) -> Value {
    json!({
        "id": a.id,
        "title": a.title,
        "kind": a.kind,
        "language": a.language,
        "version": a.version,
        "size": a.size,
    })
}

impl ArtifactTool {
    /// L'artefact, s'il appartient à cette conversation (ou au même profil et au même propriétaire).
    pub(super) async fn owned(&self, session: &str, id: &str) -> Result<Artifact, String> {
        if !neo_store::valid_artifact_id(id) {
            return Err("no artifact with this id".into());
        }
        let a = self.store.artifact_get(id).await.map_err(failure)?;
        if a.session_id.as_deref() == Some(session) {
            return Ok(a);
        }
        let rec = self
            .store
            .get_session(&SessionId(session.to_owned()))
            .await
            .map_err(|_| "the session could not be read".to_owned())?;
        let owner = self
            .store
            .session_owner(&SessionId(session.to_owned()))
            .await
            .unwrap_or(None);
        let same_owner = match (&a.owner, &owner) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            (None, None) => true,
            _ => false,
        };
        if a.profile == rec.profile && same_owner {
            Ok(a)
        } else {
            Err("no artifact with this id".into())
        }
    }
}

#[async_trait::async_trait]
impl Tool for ArtifactTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": TOOL_NAME,
            "description": "Create and revise artifacts: self-contained deliverables the user will view, \
                reuse or download outside the chat (a report or document in Markdown, a standalone HTML \
                page or app, an SVG image, a source file, plain text). The user sees each artifact in its \
                own panel, with every version kept. Use one for substantial content (roughly 15+ lines, or \
                anything meant to be kept); keep short answers and snippets in the chat. To change an \
                artifact, revise it (action `edit` for a targeted change, `update` to rewrite it) instead \
                of creating a new one. HTML must be a complete page with inline CSS and JS: it runs \
                sandboxed with no network access, so no external scripts, fonts or images. A `diagram` \
                is a draw.io file: UNCOMPRESSED XML, `<mxfile><diagram id=\"p1\" name=\"Page-1\">\
                <mxGraphModel><root><mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/>` then your \
                `<mxCell id=\"2\" value=\"Label\" style=\"rounded=1;\" vertex=\"1\" parent=\"1\">\
                <mxGeometry x=\"40\" y=\"40\" width=\"120\" height=\"60\" as=\"geometry\"/></mxCell>` \
                for boxes and `<mxCell id=\"3\" edge=\"1\" parent=\"1\" source=\"2\" target=\"4\">\
                <mxGeometry relative=\"1\" as=\"geometry\"/></mxCell>` for arrows, closed properly; \
                give every cell a unique id. A `mermaid` artifact is Mermaid source text (flowchart, \
                sequence, class, state, gantt…) that the person sees rendered and can correct in the \
                Studio. An `excalidraw` artifact is a JSON scene `{\"type\":\"excalidraw\",\"version\":2,\
                \"elements\":[…],\"appState\":{},\"files\":{}}` (each element has `id`, `type` such as \
                `rectangle`, `ellipse`, `arrow`, `text`, numbers `x`, `y`, `width`, `height`; an arrow or \
                line also has `points` [[0,0],[dx,dy]]; a label is its own `text` element with `text`), best left to hand drawing: prefer \
                `mermaid` or `diagram` when you create a diagram yourself. The person can correct these \
                by hand in the Studio, so always `read` an artifact again before changing it.",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["create", "update", "edit", "read", "list"]},
                    "id": {"type": "string", "description": "Artifact id (update, edit, read)."},
                    "title": {"type": "string", "description": "Short title (create; optional on update to rename)."},
                    "kind": {"type": "string", "enum": ARTIFACT_KINDS, "description": "create: markdown, html, svg, code, text, diagram (draw.io XML), mermaid (source) or excalidraw (JSON scene)."},
                    "language": {"type": "string", "description": "Language of a `code` artifact (rust, python, ts…)."},
                    "content": {"type": "string", "description": "Whole content (create, update)."},
                    "old_text": {"type": "string", "description": "edit: exact text to replace; must occur exactly once."},
                    "new_text": {"type": "string", "description": "edit: replacement text."},
                    "note": {"type": "string", "description": "Optional short description of this version."},
                    "version": {"type": "integer", "description": "read: a past version (default: latest)."}
                },
                "required": ["action"]
            }
        })
    }

    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let action = need(&args, "action")?;
        let out = match action {
            "create" => {
                if neo_store::is_media_kind(need(&args, "kind")?) {
                    return Err(
                        "videos and images are published by `video_generate` and `image_generate`"
                            .into(),
                    );
                }
                let sid = SessionId(ctx.session_id.clone());
                let rec = self
                    .store
                    .get_session(&sid)
                    .await
                    .map_err(|_| "the session could not be read".to_owned())?;
                let owner = self.store.session_owner(&sid).await.unwrap_or(None);
                let rec_cwd = rec.cwd.clone();
                let a = self
                    .store
                    .artifact_create(NewArtifact {
                        profile: rec.profile,
                        owner,
                        session_id: Some(ctx.session_id.clone()),
                        title: need(&args, "title")?.to_owned(),
                        kind: need(&args, "kind")?.to_owned(),
                        language: s(&args, "language").unwrap_or("").to_owned(),
                        content: need(&args, "content")?.to_owned(),
                    })
                    .await
                    .map_err(failure)?;
                let a = into_project_of(&self.store, a, rec_cwd.as_deref()).await;
                json!({"ok": true, "action": "create", "artifact": summary(&a)})
            }
            "update" | "edit" => {
                let id = need(&args, "id")?;
                let mut a = self.owned(&ctx.session_id, id).await?;
                let content = if action == "update" {
                    need(&args, "content")?.to_owned()
                } else {
                    let old = need(&args, "old_text")?;
                    let new = s(&args, "new_text").unwrap_or("");
                    if old.is_empty() {
                        return Err("`old_text` must not be empty".into());
                    }
                    let cur = self
                        .store
                        .artifact_version(id, None)
                        .await
                        .map_err(failure)?;
                    match cur.content.matches(old).count() {
                        1 => cur.content.replacen(old, new, 1),
                        0 => {
                            return Err(
                                "`old_text` was not found in the latest version; read it again"
                                    .into(),
                            )
                        }
                        n => {
                            return Err(format!(
                                "`old_text` occurs {n} times; include more context so it is unique"
                            ))
                        }
                    }
                };
                if content.len() > MAX_ARTIFACT_BYTES {
                    return Err(failure(StoreError::TooLarge {
                        size: content.len(),
                        max: MAX_ARTIFACT_BYTES,
                    }));
                }
                if let Some(t) = s(&args, "title").filter(|t| !t.trim().is_empty() && *t != a.title)
                {
                    a = self.store.artifact_rename(id, t).await.map_err(failure)?;
                }
                let before = a.version;
                let a = self
                    .store
                    .artifact_write(id, &content, s(&args, "note").unwrap_or(""), "agent")
                    .await
                    .map_err(failure)?;
                json!({"ok": true, "action": action, "artifact": summary(&a), "changed": a.version != before})
            }
            "read" => {
                let id = need(&args, "id")?;
                let a = self.owned(&ctx.session_id, id).await?;
                let version = args.get("version").and_then(Value::as_i64);
                let v = self
                    .store
                    .artifact_version(id, version)
                    .await
                    .map_err(failure)?;
                json!({"ok": true, "action": "read", "artifact": summary(&a), "version": v.version, "content": v.content})
            }
            "list" => {
                let list = self
                    .store
                    .artifact_list(ArtifactQuery {
                        session_id: Some(ctx.session_id.clone()),
                        limit: LIST_LIMIT,
                        ..Default::default()
                    })
                    .await
                    .map_err(failure)?;
                json!({"ok": true, "action": "list", "artifacts": list.iter().map(summary).collect::<Vec<_>>()})
            }
            other => {
                return Err(format!(
                    "unknown action `{}`: use create, update, edit, read or list",
                    other.chars().take(32).collect::<String>()
                ))
            }
        };
        Ok(ToolOutput {
            content: out.to_string(),
            truncated: false,
        })
    }
}
