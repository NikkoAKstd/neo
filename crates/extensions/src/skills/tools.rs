//! Outils `skills_list` et `skill_view` (schémas et formes d'upstream, `tools/skills_tool.py`).
//!
//! Les échecs sont des résultats JSON `{"success":false,"error":…}` (le modèle les lit),
//! jamais des erreurs d'outil. Le chemin absolu du skill n'est jamais renvoyé.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::{json, Value};

use super::catalog::{list_linked, only_normal_components, read_regular, ReadError};
use super::{
    SkillCatalog, SkillMeta, LINKED_FILE_MAX_BYTES, SKILL_MD_MAX_BYTES, SKILL_VIEW_MAX_OUTPUT,
};

/// Source vivante des skills pour les outils. L'activation est **par profil** : un skill activé
/// pour un profil n'est vu que des sessions de ce profil.
#[async_trait::async_trait]
pub trait SkillSource: Send + Sync {
    /// Profil de la session (`default` si elle est inconnue).
    async fn profile_of(&self, session_id: &str) -> String;
    /// Catalogue des skills **activés pour ce profil**, tel qu'il est à l'instant de l'appel.
    fn enabled_catalog(&self, profile: &str) -> Arc<SkillCatalog>;
    /// `false` si le skill est désactivé pour ce profil (état d'activation ou configuration).
    /// Un nom inconnu n'est pas « désactivé » : il vaut `true`.
    fn is_enabled(&self, profile: &str, name: &str) -> bool;
    /// Le modèle vient de charger le `SKILL.md` de `name` (journal d'usage). Sans effet par défaut.
    async fn note_loaded(&self, _profile: &str, _session_id: &str, _name: &str) {}
}

const REL_ERROR: &str = "file_path must be relative to the skill directory";

fn fail(msg: impl Into<String>) -> Value {
    json!({"success": false, "error": msg.into()})
}

fn output(v: Value) -> ToolOutput {
    ToolOutput {
        content: v.to_string(),
        truncated: false,
    }
}

pub struct SkillsListTool {
    src: Arc<dyn SkillSource>,
}

impl SkillsListTool {
    pub fn new(src: Arc<dyn SkillSource>) -> Self {
        SkillsListTool { src }
    }
}

#[async_trait::async_trait]
impl Tool for SkillsListTool {
    fn name(&self) -> &str {
        "skills_list"
    }

    fn schema(&self) -> Value {
        json!({
            "name": "skills_list",
            "description": "List available skills (name + description). Use skill_view(name) to load full content.",
            "parameters": {
                "type": "object",
                "properties": {
                    "category": {
                        "type": "string",
                        "description": "Optional category filter to narrow results"
                    }
                },
                "required": []
            }
        })
    }

    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }

    fn max_output_bytes(&self) -> usize {
        SKILL_VIEW_MAX_OUTPUT
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let profile = self.src.profile_of(&ctx.session_id).await;
        let catalog = self.src.enabled_catalog(&profile);
        if catalog.skills().is_empty() {
            return Ok(output(json!({
                "success": true, "skills": [], "categories": [],
                "message": "No skills found in skills/ directory."
            })));
        }
        let category = args
            .get("category")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty());
        let skills: Vec<&SkillMeta> = catalog
            .skills()
            .iter()
            .filter(|s| category.is_none_or(|c| s.category.as_deref() == Some(c)))
            .collect();
        let mut categories: Vec<&str> = skills
            .iter()
            .filter_map(|s| s.category.as_deref())
            .collect();
        categories.sort();
        categories.dedup();
        let rows: Vec<Value> = skills
            .iter()
            .map(|s| json!({"name": s.name, "description": s.description, "category": s.category}))
            .collect();
        Ok(output(json!({
            "success": true, "skills": rows, "categories": categories,
            "count": rows.len(),
            "hint": "Use skill_view(name) to see full content, tags, and linked files"
        })))
    }
}

pub struct SkillViewTool {
    src: Arc<dyn SkillSource>,
}

impl SkillViewTool {
    pub fn new(src: Arc<dyn SkillSource>) -> Self {
        SkillViewTool { src }
    }
}

#[async_trait::async_trait]
impl Tool for SkillViewTool {
    fn name(&self) -> &str {
        "skill_view"
    }

    fn schema(&self) -> Value {
        json!({
            "name": "skill_view",
            "description": "Load a skill's SKILL.md, or one of its linked references, templates or scripts. The first call returns SKILL.md plus a 'linked_files' dict; call again with file_path to read one.",
            "parameters": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "The skill name (use skills_list to see available skills)."
                    },
                    "file_path": {
                        "type": "string",
                        "description": "OPTIONAL: Path to a linked file within the skill (e.g., 'references/api.md', 'templates/config.yaml', 'scripts/validate.py'). Omit to get the main SKILL.md content."
                    }
                },
                "required": ["name"]
            }
        })
    }

    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }

    fn max_output_bytes(&self) -> usize {
        SKILL_VIEW_MAX_OUTPUT
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let profile = self.src.profile_of(&ctx.session_id).await;
        let name = args
            .get("name")
            .and_then(Value::as_str)
            .ok_or("name is required")?
            .to_owned();
        let file_path = args
            .get("file_path")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let src = self.src.clone();
        let (p2, n2, whole) = (profile.clone(), name.clone(), file_path.is_none());
        let v = tokio::task::spawn_blocking(move || {
            view(src.as_ref(), &profile, &name, file_path.as_deref())
        })
        .await
        .map_err(|e| e.to_string())?;
        if whole && v.get("success") == Some(&Value::Bool(true)) {
            self.src.note_loaded(&p2, &ctx.session_id, &n2).await;
        }
        Ok(output(v))
    }
}

/// Le nom n'est jamais joint à un chemin : il sert de clé dans le catalogue.
fn view(src: &dyn SkillSource, profile: &str, name: &str, file_path: Option<&str>) -> Value {
    let catalog = src.enabled_catalog(profile);
    let Some(meta) = catalog.get(name) else {
        if !src.is_enabled(profile, name) {
            return fail(format!(
                "Skill '{name}' is disabled. Enable it with `neo skills` or inspect the files directly on disk."
            ));
        }
        return fail(format!("Skill '{name}' not found."));
    };
    match file_path {
        Some(p) => serve_file(meta, p),
        None => serve_skill_md(meta),
    }
}

fn serve_skill_md(meta: &SkillMeta) -> Value {
    let content = match read_regular(&meta.dir.join("SKILL.md"), SKILL_MD_MAX_BYTES) {
        Ok(c) => c,
        Err(_) => return fail(format!("File not found: {}", meta.rel_path)),
    };
    let (files, _) = list_linked(&meta.dir, 50);
    let linked = if files.is_empty() {
        Value::Null
    } else {
        json!(files)
    };
    let hint = if files.is_empty() {
        Value::Null
    } else {
        json!("To view linked files, call skill_view(name, file_path) where file_path is e.g. 'references/api.md' or 'assets/config.yaml'")
    };
    json!({
        "success": true, "name": meta.name, "description": meta.description,
        "tags": meta.tags, "related_skills": meta.related_skills,
        "content": content, "path": meta.rel_path,
        "linked_files": linked, "usage_hint": hint
    })
}

fn serve_file(meta: &SkillMeta, file_path: &str) -> Value {
    let rel = Path::new(file_path);
    if file_path.is_empty()
        || file_path.contains(['\0', '\\'])
        || !only_normal_components(rel)
        || file_path.as_bytes().get(1) == Some(&b':')
    {
        return fail(REL_ERROR);
    }
    let not_found = || fail(format!("File not found: {file_path}"));
    // Le dossier du skill lui-même ne doit pas avoir été remplacé par un lien depuis le scan.
    match fs::symlink_metadata(&meta.dir) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
        _ => return not_found(),
    }
    let mut cur = meta.dir.clone();
    let comps: Vec<_> = rel
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .collect();
    if comps.is_empty() {
        return fail(REL_ERROR);
    }
    for (i, c) in comps.iter().enumerate() {
        cur.push(c.as_os_str());
        let Ok(md) = fs::symlink_metadata(&cur) else {
            return not_found();
        };
        if md.file_type().is_symlink() {
            return fail(REL_ERROR);
        }
        let last = i + 1 == comps.len();
        if (last && !md.is_file()) || (!last && !md.is_dir()) {
            return not_found();
        }
    }
    match read_regular(&cur, LINKED_FILE_MAX_BYTES) {
        Ok(content) => json!({
            "success": true, "name": meta.name, "file": file_path, "content": content
        }),
        Err(ReadError::TooLarge) => fail(format!("File too large: {file_path}")),
        Err(ReadError::NotUtf8) => fail(format!("File is not valid UTF-8: {file_path}")),
        Err(_) => not_found(),
    }
}
