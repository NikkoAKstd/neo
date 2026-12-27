//! `skill_manage` : l'agent lit et modifie un skill existant (`tools/skill_manager_tool.py`).
//!
//! Actions : `view` (lecture), `edit` (remplace `SKILL.md`), `patch` (remplace un texte, dans
//! `SKILL.md` ou un fichier lié), `delete` (le skill entier), `write_file` et `remove_file`
//! (fichiers de `references/`, `templates/`, `scripts/`, `assets/`). La création reste
//! `skill_create` (désactivé jusqu'à activation humaine).
//!
//! Garde-fous, tous testés :
//! - **opt-in** (`skills.agent_manage`), jamais pour un run cron ni un sous-agent ;
//! - **chaque écriture ouvre une carte qui montre le diff complet**, ni mémorisable pour la
//!   session ni « toujours autorisée » ; un appel mal formé ou refusé n'ouvre pas de carte ;
//! - le périmètre est `skills/` : le nom du skill sert de clé dans le catalogue, jamais de chemin ;
//!   les chemins de fichiers sont validés (pas de `..`, absolu, lien, fichier caché) ;
//! - **sauvegarde** de la version précédente avant toute écriture (restauration possible) ;
//! - le résultat est revalidé (en-tête, taille, nom inchangé) et **rescanné** (un verdict
//!   `dangerous` est refusé), comme un skill installé ;
//! - la carte est liée à l'état du disque : si le skill change entre la carte et l'écriture,
//!   l'écriture est refusée ;
//! - un skill que le profil ne voit pas (désactivé, hors catégorie `agent/`) n'est ni lu ni modifié.
//!
//! Écarts assumés : une seule opération par appel (pas de lot atomique), `patch` sans appariement
//! approché (texte exact, unique sauf `replace_all`), pas de journal « ledger » (le journal du
//! serveur et les sauvegardes y suppléent).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::backup;
use super::diff::{files_diff, unified_diff};
use super::fsutil::{read_skill_dir, remove_skill_dir, valid_file_rel, write_skill_dir, Files};
use super::guard::{content_hash, scan_skill, Verdict};
use super::{
    frontmatter, SkillCatalog, SkillMeta, AGENT_CATEGORY, DESCRIPTION_MAX_CHARS,
    LINKED_FILE_MAX_BYTES, MAX_FILES_PER_SKILL, SKILL_MD_MAX_BYTES,
};
use crate::memory::threat_findings;

pub const MANAGE_TOOL: &str = "skill_manage";
/// Most operations of one `operations` call.
const MAX_BATCH: usize = 12;
/// Sous-dossiers où `write_file` et `remove_file` agissent.
pub const ALLOWED_SUBDIRS: [&str; 4] = ["references", "templates", "scripts", "assets"];

/// Événement après une écriture : l'hôte recharge le catalogue et tient ses journaux.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManageEvent {
    Written {
        name: String,
    },
    Deleted {
        name: String,
        was_agent_category: bool,
    },
}

#[async_trait::async_trait]
pub trait SkillManageHost: Send + Sync {
    fn root(&self) -> PathBuf;
    /// Catalogue complet (activés ou non).
    fn catalog(&self) -> Arc<SkillCatalog>;
    async fn session_profile(&self, session_id: &str) -> String;
    /// État d'activation effectif pour ce profil ;  : activé pour au moins un profil (la
    /// carte d'approbation ne connaît pas la session).
    fn is_visible(&self, profile: Option<&str>, name: &str) -> bool;
    async fn after_change(&self, event: ManageEvent);
    /// The agent may change ITS OWN skills (category `agent/`) without an approval card: they are
    /// still validated, scanned, size-bounded and backed up. A skill written by a person always
    /// asks for a card. Default: every change asks.
    fn agent_skills_without_card(&self) -> bool {
        false
    }
    /// A skill whose content a person locked (`skills.locked`): the agent reads it, never writes it.
    fn is_locked(&self, _name: &str) -> bool {
        false
    }
    /// Why the agent may neither read nor change this skill (a person revoked it), if so.
    fn refusal(&self, _name: &str) -> Option<String> {
        None
    }
    /// Called before the new files of an agent skill are written: records this version in the
    /// trust lifecycle. Returns why it is held for a person, if it is.
    async fn propose(
        &self,
        _session_id: &str,
        _name: &str,
        _files: &Files,
    ) -> Result<Option<String>, String> {
        Ok(None)
    }
}

pub struct SkillManageTool {
    host: Arc<dyn SkillManageHost>,
    /// Cartes montrées : `(clé de l'appel, empreinte avant, empreinte après)`.
    shown: Mutex<VecDeque<(String, String, String)>>,
}

impl SkillManageTool {
    pub fn new(host: Arc<dyn SkillManageHost>) -> Self {
        SkillManageTool {
            host,
            shown: Mutex::new(VecDeque::new()),
        }
    }
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

/// Ce qu'un appel fera, calculé sans rien écrire.
#[derive(Debug)]
pub struct Plan {
    pub action: String,
    pub name: String,
    pub rel: String,
    pub meta_category_is_agent: bool,
    pub before: Files,
    pub after: Option<Files>,
    /// Texte de la carte : résumé puis diff complet.
    pub card: String,
}

fn rel_of(meta: &SkillMeta) -> String {
    meta.rel_path
        .strip_prefix("skills/")
        .and_then(|p| p.strip_suffix("/SKILL.md"))
        .unwrap_or("")
        .to_owned()
}

fn find<'a>(files: &'a Files, p: &str) -> Option<&'a Vec<u8>> {
    files.iter().find(|(q, _)| q == p).map(|(_, b)| b)
}

fn put(files: &mut Files, p: &str, bytes: Vec<u8>) {
    match files.iter_mut().find(|(q, _)| q == p) {
        Some(slot) => slot.1 = bytes,
        None => {
            files.push((p.to_owned(), bytes));
            files.sort_by(|a, b| a.0.cmp(&b.0));
        }
    }
}

/// `SKILL.md` valide : en-tête lisible, `name` inchangé (s'il y en a un), description non vide,
/// taille bornée, pas de caractère de contrôle (hors `\n`, `\r`, `\t`), pas de second en-tête.
pub fn validate_skill_md(text: &str, expected_name: &str) -> Result<(), String> {
    if text.len() > SKILL_MD_MAX_BYTES {
        return Err(format!("SKILL.md larger than {SKILL_MD_MAX_BYTES} bytes"));
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err("SKILL.md contains control characters".into());
    }
    if !text.starts_with("---\n") && !text.starts_with("---\r\n") {
        return Err("SKILL.md must start with a front matter block (--- … ---)".into());
    }
    let (header, body) = frontmatter::parse(text).map_err(|e| format!("front matter: {e}"))?;
    if let Some(n) = &header.name {
        if n.trim() != expected_name {
            return Err("the skill cannot be renamed: `name` must stay the same".into());
        }
    }
    let desc = header.description.as_deref().map(str::trim).unwrap_or("");
    if desc.is_empty() {
        return Err("front matter needs a non-empty `description`".into());
    }
    if desc.chars().count() > DESCRIPTION_MAX_CHARS {
        return Err(format!(
            "description longer than {DESCRIPTION_MAX_CHARS} characters"
        ));
    }
    if body.trim().is_empty() {
        return Err("SKILL.md has no body after the front matter".into());
    }
    if body.lines().any(|l| l.trim_end() == "---")
        && body.lines().next().is_some_and(|l| l.trim_end() == "---")
    {
        return Err("the body must not start with a second front matter block".into());
    }
    Ok(())
}

/// Contrôle du résultat : `SKILL.md`, taille des fichiers, nombre, scan.
pub fn check_result(name: &str, files: &Files) -> Result<(), String> {
    let md = find(files, "SKILL.md").ok_or("SKILL.md is missing")?;
    let md = std::str::from_utf8(md).map_err(|_| "SKILL.md is not valid UTF-8".to_string())?;
    validate_skill_md(md, name)?;
    if files.len() > MAX_FILES_PER_SKILL {
        return Err(format!("more than {MAX_FILES_PER_SKILL} files"));
    }
    for (p, b) in files {
        if p != "SKILL.md" && b.len() > LINKED_FILE_MAX_BYTES {
            return Err(format!("{p} is larger than {LINKED_FILE_MAX_BYTES} bytes"));
        }
    }
    let flagged: Vec<&str> = threat_findings(md).into_iter().collect();
    if !flagged.is_empty() {
        return Err(format!(
            "refused by the safety filter ({}): rewrite the text without those patterns",
            flagged.join(", ")
        ));
    }
    let report = scan_skill(name, files);
    if report.verdict == Verdict::Dangerous {
        return Err(format!(
            "refused: the result would scan as dangerous ({})",
            report.summary
        ));
    }
    Ok(())
}

fn subdir_ok(file_path: &str) -> Result<(), String> {
    if !valid_file_rel(file_path) {
        return Err(
            "file_path must be relative to the skill directory (no .., no absolute path)".into(),
        );
    }
    let first = file_path.split('/').next().unwrap_or("");
    if !ALLOWED_SUBDIRS.contains(&first) || !file_path.contains('/') {
        return Err(format!(
            "file_path must be inside one of: {}",
            ALLOWED_SUBDIRS.join(", ")
        ));
    }
    Ok(())
}

impl SkillManageTool {
    /// Calcule l'effet de l'appel. `Err` : texte lu par le modèle ; aucune carte. Une liste
    /// `operations` de plusieurs éléments (upstream) s'applique dans l'ordre, EN CUMUL, à UN seul
    /// skill : une seule carte montre le résultat final, et l'ensemble s'écrit ou rien.
    fn plan(&self, profile: Option<&str>, args: &Value) -> Result<Plan, String> {
        let Some(ops) = args.get("operations") else {
            return self.plan_one(profile, args, None);
        };
        let ops = ops
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= MAX_BATCH)
            .ok_or_else(|| format!("`operations` must hold 1 to {MAX_BATCH} operations"))?;
        let name = ops[0]
            .get("name")
            .and_then(Value::as_str)
            .ok_or("each operation needs the `name` of its skill")?;
        let mut first: Option<Plan> = None;
        let mut working: Option<Files> = None;
        for (i, op) in ops.iter().enumerate() {
            if op.get("name").and_then(Value::as_str) != Some(name) {
                return Err(
                    "all the operations of one call must name the SAME skill (one card shows the \
                     result); send another call for another skill"
                        .into(),
                );
            }
            let action = text(op, "action").unwrap_or("");
            if matches!(action, "view" | "delete") && ops.len() > 1 {
                return Err(format!(
                    "`{action}` cannot be combined with other operations: send it alone"
                ));
            }
            let p = self
                .plan_one(profile, op, working.clone())
                .map_err(|e| format!("operation {}: {e}", i + 1))?;
            working = p.after.clone();
            if first.is_none() {
                first = Some(p);
            }
        }
        let mut plan = first.ok_or("`operations` is empty")?;
        let after = working.ok_or("nothing would change")?;
        plan.card = format!(
            "skill_manage batch {name} ({} operations, applied together)\nA backup of the current version is kept. The change reaches new sessions of the profiles that have this skill enabled.\n{}",
            ops.len(),
            files_diff(&plan.before, &after)
        );
        plan.action = "batch".into();
        plan.after = Some(after);
        Ok(plan)
    }

    /// One operation, over the files of the skill on disk or (`base`) over the result of the
    /// operations before it.
    fn plan_one(
        &self,
        profile: Option<&str>,
        args: &Value,
        base: Option<Files>,
    ) -> Result<Plan, String> {
        let action = text(args, "action").ok_or("`action` must be a string")?;
        let name = text(args, "name").ok_or("`name` must be a string")?;
        if !super::catalog::valid_name(name) {
            return Err("invalid skill name".into());
        }
        let catalog = self.host.catalog();
        let meta = catalog
            .get(name)
            .ok_or_else(|| format!("Skill '{name}' not found."))?;
        if let Some(why) = self.host.refusal(name) {
            return Err(why);
        }
        if action != "view" && self.host.is_locked(name) {
            return Err(format!(
                "Skill '{name}' is locked by a person (skills.locked): it can be read, not changed."
            ));
        }
        let in_agent = meta.category.as_deref() == Some(AGENT_CATEGORY);
        if !in_agent && !self.host.is_visible(profile, name) {
            return Err(format!(
                "Skill '{name}' is disabled for this profile: it cannot be read or changed by the agent."
            ));
        }
        if !meta.rel_path.starts_with("skills/") {
            return Err(format!(
                "Skill '{name}' is provided by a plugin: it is read-only for the agent (use skill_view to read it)."
            ));
        }
        let rel = rel_of(meta);
        let before = match base {
            Some(b) => b,
            None => read_skill_dir(&self.host.root().join(&rel))
                .map_err(|e| format!("cannot read the skill ({e})"))?,
        };
        let mut after = before.clone();
        let mut card = String::new();
        match action {
            "view" => {
                return Ok(Plan {
                    action: action.into(),
                    name: name.into(),
                    rel,
                    meta_category_is_agent: in_agent,
                    before,
                    after: None,
                    card,
                });
            }
            "edit" => {
                let content =
                    text(args, "content").ok_or("`content` (the full SKILL.md) is required")?;
                put(&mut after, "SKILL.md", content.as_bytes().to_vec());
            }
            "patch" => {
                let old = text(args, "old_string")
                    .filter(|s| !s.is_empty())
                    .ok_or("`old_string` is required")?;
                let new = text(args, "new_string")
                    .ok_or("`new_string` is required (empty deletes the match)")?;
                let replace_all = args
                    .get("replace_all")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let target = text(args, "file_path").unwrap_or("SKILL.md");
                if target != "SKILL.md" {
                    subdir_ok(target)?;
                }
                let bytes =
                    find(&before, target).ok_or_else(|| format!("File not found: {target}"))?;
                let cur = std::str::from_utf8(bytes)
                    .map_err(|_| "the file is not valid UTF-8".to_string())?;
                let n = cur.matches(old).count();
                if n == 0 {
                    return Err("old_string was not found (the match is exact)".into());
                }
                if n > 1 && !replace_all {
                    return Err(format!(
                        "old_string matches {n} times: add context or set replace_all"
                    ));
                }
                let next = if replace_all {
                    cur.replace(old, new)
                } else {
                    cur.replacen(old, new, 1)
                };
                put(&mut after, target, next.into_bytes());
            }
            "write_file" => {
                let p = text(args, "file_path").ok_or("`file_path` is required")?;
                subdir_ok(p)?;
                let c = text(args, "file_content").ok_or("`file_content` is required")?;
                if c.chars()
                    .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
                {
                    return Err("file_content contains control characters".into());
                }
                put(&mut after, p, c.as_bytes().to_vec());
            }
            "remove_file" => {
                let p = text(args, "file_path").ok_or("`file_path` is required")?;
                subdir_ok(p)?;
                if find(&before, p).is_none() {
                    return Err(format!("File not found: {p}"));
                }
                after.retain(|(q, _)| q != p);
            }
            "delete" => {
                let list: Vec<&str> = before.iter().map(|(p, _)| p.as_str()).collect();
                card = format!(
                    "skill_manage delete {name}\nThe whole skill is removed ({} file(s): {}).\nA backup of the current version is kept.\n",
                    before.len(),
                    list.join(", ")
                );
                return Ok(Plan {
                    action: action.into(),
                    name: name.into(),
                    rel,
                    meta_category_is_agent: in_agent,
                    before,
                    after: None,
                    card,
                });
            }
            "create" => {
                return Err(
                    "New skills are created with the `skill_create` tool, not skill_manage".into(),
                );
            }
            other => {
                return Err(format!(
                    "Unknown action '{other}'. Use: view, edit, patch, delete, write_file, remove_file"
                ));
            }
        }
        if after == before {
            return Err("nothing would change".into());
        }
        check_result(name, &after)?;
        let diff = if action == "edit" || action == "patch" {
            let target = if action == "edit" {
                "SKILL.md"
            } else {
                text(args, "file_path").unwrap_or("SKILL.md")
            };
            let o = find(&before, target)
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            let n = find(&after, target)
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            unified_diff(target, &o, &n)
        } else {
            files_diff(&before, &after)
        };
        card = format!(
            "skill_manage {action} {name}\nA backup of the current version is kept. The change reaches new sessions of the profiles that have this skill enabled.\n{diff}"
        );
        Ok(Plan {
            action: action.into(),
            name: name.into(),
            rel,
            meta_category_is_agent: in_agent,
            before,
            after: Some(after),
            card,
        })
    }

    fn key(args: &Value) -> String {
        let mut h = Sha256::new();
        h.update(args.to_string().as_bytes());
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
}

fn fail(msg: impl Into<String>) -> ToolOutput {
    ToolOutput {
        content: json!({"success": false, "error": msg.into()}).to_string(),
        truncated: false,
    }
}

#[async_trait::async_trait]
impl Tool for SkillManageTool {
    fn name(&self) -> &str {
        MANAGE_TOOL
    }

    fn schema(&self) -> Value {
        json!({
            "name": MANAGE_TOOL,
            "description": format!(
                "Read or change an existing skill (your procedural memory). Actions: view, patch (a \
                 targeted old_string/new_string fix: preferred), edit (full SKILL.md), write_file / \
                 remove_file (files in {}), delete. Skills you created yourself (category `agent`) are \
                 changed at once; a skill a person wrote is shown to the user as a full diff and \
                 applied only after approval. The previous version is always backed up. New skills go \
                 through skill_create. Write lessons, not logs; keep descriptions to one line.",
                ALLOWED_SUBDIRS.join(", ")
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["view", "patch", "edit", "write_file", "remove_file", "delete"]},
                    "name": {"type": "string", "description": "The skill name."},
                    "content": {"type": "string", "description": "edit: the full SKILL.md (front matter + body)."},
                    "old_string": {"type": "string", "description": "patch: exact text to find."},
                    "new_string": {"type": "string", "description": "patch: replacement (empty deletes the match)."},
                    "replace_all": {"type": "boolean", "description": "patch: replace every match."},
                    "file_path": {"type": "string", "description": "Path inside the skill, e.g. references/api.md (patch, write_file, remove_file, view)."},
                    "file_content": {"type": "string", "description": "write_file: the file text."},
                    "operations": {
                        "type": "array",
                        "maxItems": MAX_BATCH,
                        "description": "Several changes to ONE skill in one call, applied in order and together under one card (each item: action, name, and that action's fields; not view or delete). Use it instead of the flat fields above.",
                        "items": {"type": "object"}
                    }
                },
                "required": [],
                "additionalProperties": false
            }
        })
    }

    /// Upstream's call shape is an `operations` list (each item names its skill). Here each change
    /// is approved on its own card, so a ONE-item list is flattened to the flat shape; a longer
    /// list is refused with a message that says to send them one at a time (see `plan`). A `patch`
    /// that carries a whole `content` is upstream's full rewrite: `edit` here.
    fn prepare_args(&self, _session: &str, mut args: Value) -> Value {
        if let Value::Object(m) = &mut args {
            if let Some(Value::Array(ops)) = m.get("operations").cloned() {
                if ops.len() == 1 {
                    if let Value::Object(op) = &ops[0] {
                        m.remove("operations");
                        for (k, v) in op {
                            m.entry(k.clone()).or_insert_with(|| v.clone());
                        }
                    }
                }
            }
            if m.get("action").and_then(Value::as_str) == Some("patch")
                && m.contains_key("content")
                && !m.contains_key("old_string")
            {
                m.insert("action".into(), Value::String("edit".into()));
            }
        }
        args
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        let action = match args.get("operations") {
            Some(_) => "batch",
            None => text(args, "action")?,
        };
        if action == "view" {
            return None;
        }
        // Le profil n'est pas connu ici : l'activation est revérifiée dans `call` avec le vrai
        // profil ; la carte ne s'ouvre que pour un skill visible d'au moins un profil.
        let plan = self.plan(None, args).ok()?;
        if plan.meta_category_is_agent && self.host.agent_skills_without_card() {
            return None;
        }
        let new_hash = plan
            .after
            .as_ref()
            .map_or_else(|| "deleted".to_owned(), |a| content_hash(a));
        {
            let mut shown = self.shown.lock().unwrap_or_else(|p| p.into_inner());
            shown.push_back((Self::key(args), content_hash(&plan.before), new_hash));
            while shown.len() > 32 {
                shown.pop_front();
            }
        }
        Some(ApprovalSpec {
            command: plan.card.trim_end().to_owned(),
            description: "Change a skill. The previous version is backed up; the change is shown in full above".into(),
            pattern_key: format!("{MANAGE_TOOL}:{}:{}", plan.action, plan.name),
            allow_session: false,
            allow_permanent: false,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let profile = self.host.session_profile(&ctx.session_id).await;
        let plan = match self.plan(Some(&profile), &args) {
            Ok(p) => p,
            Err(e) => return Ok(fail(e)),
        };
        let root = self.host.root();
        if plan.action == "view" {
            let target = text(&args, "file_path").unwrap_or("SKILL.md");
            if target != "SKILL.md" && !valid_file_rel(target) {
                return Ok(fail("file_path must be relative to the skill directory"));
            }
            return Ok(match find(&plan.before, target) {
                Some(b) => match std::str::from_utf8(b) {
                    Ok(t) => ToolOutput {
                        content:
                            json!({"success": true, "name": plan.name, "file": target, "content": t,
                            "files": plan.before.iter().map(|(p, _)| p).collect::<Vec<_>>()})
                            .to_string(),
                        truncated: false,
                    },
                    Err(_) => fail("the file is not valid UTF-8"),
                },
                None => fail(format!("File not found: {target}")),
            });
        }
        // La carte approuvée décrit un état précis du disque : il doit être resté le même.
        let new_hash = plan
            .after
            .as_ref()
            .map_or_else(|| "deleted".to_owned(), |a| content_hash(a));
        let ok = {
            let shown = self.shown.lock().unwrap_or_else(|p| p.into_inner());
            shown.iter().any(|(k, b, n)| {
                *k == Self::key(&args) && *b == content_hash(&plan.before) && *n == new_hash
            })
        };
        let own_skill = plan.meta_category_is_agent && self.host.agent_skills_without_card();
        if !ok && !own_skill {
            return Ok(fail(
                "the skill changed since the approval card was shown (or no card was shown): nothing was written, retry",
            ));
        }
        let name = plan.name.clone();
        let rel = plan.rel.clone();
        // Recorded before the write, so that a held version is never served.
        let held = match &plan.after {
            Some(files) if plan.meta_category_is_agent => {
                match self.host.propose(&ctx.session_id, &name, files).await {
                    Ok(held) => held,
                    Err(e) => return Ok(fail(format!("nothing was written: {e}"))),
                }
            }
            _ => None,
        };
        let result = {
            let root = root.clone();
            let after = plan.after.clone();
            let rel = rel.clone();
            let name = name.clone();
            tokio::task::spawn_blocking(move || -> Result<String, String> {
                let backup_id = backup::create(&root, &rel, &name)?;
                match after {
                    Some(files) => write_skill_dir(&root, &rel, &files, true)?,
                    None => {
                        remove_skill_dir(&root, &rel)?;
                    }
                }
                Ok(backup_id)
            })
            .await
            .map_err(|e| e.to_string())?
        };
        let backup_id = match result {
            Ok(b) => b,
            Err(e) => {
                // Brings the lifecycle record back in line with what is on disk.
                self.host.after_change(ManageEvent::Written { name }).await;
                return Ok(fail(format!("nothing was written: {e}")));
            }
        };
        let event = if plan.after.is_some() {
            ManageEvent::Written { name: name.clone() }
        } else {
            ManageEvent::Deleted {
                name: name.clone(),
                was_agent_category: plan.meta_category_is_agent,
            }
        };
        self.host.after_change(event).await;
        let message = match held {
            Some(why) => format!(
                "Saved, but this version is HELD for a person to review ({why}). No session sees it \
                 until they accept it. The previous version was backed up."
            ),
            None => "Done. The previous version was backed up; new sessions see the change.".into(),
        };
        Ok(ToolOutput {
            content: json!({
                "success": true, "name": name, "action": plan.action, "backup": backup_id,
                "message": message
            })
            .to_string(),
            truncated: false,
        })
    }
}
