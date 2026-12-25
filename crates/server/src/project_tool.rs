//! `project_share` : l'agent partage un projet de son profil avec d'autres profils (ou tous).
//!
//! Un projet est un nom et des dossiers de l'hôte, propres à un profil (son propriétaire). Partagé,
//! il est VU des profils choisis (leur liste de projets, leurs propres sessions rangées dans ses
//! dossiers) ; les sessions et les fichiers ne sont pas partagés, et le partage ne donne aucun accès aux
//! dossiers (`tools.roots` et les droits de chaque profil décident toujours).
//!
//! Garde-fous (mêmes principes que `profile_create`) :
//! - **opt-in** (`profiles.agent_create`), jamais pour un run cron ou Kanban ni un sous-agent, ni un
//!   script `execute_code` ;
//! - une carte d'approbation montre le projet, ses dossiers, l'état actuel et le nouvel état, sans
//!   pouvoir être mémorisée ni « toujours autorisée » ;
//! - seulement SES projets : le profil de la session qui appelle, jamais un autre (la session est posée
//!   par le serveur, le modèle ne peut pas en nommer une) ;
//! - des profils qui EXISTENT, ou `*` pour tous ; la liste remplace l'ancienne (`[]` : fin du partage) ;
//! - journal : jamais un nom de projet ni de dossier.

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use neo_store::profile::canonical_profile_name;
use neo_store::profiles::ProfileRegistry;
use neo_store::{Project, Store, SHARE_ALL};
use serde_json::{json, Value};

pub const TOOL_NAME: &str = "project_share";
/// Clé interne que `prepare_args` pose (et écrase toujours) : la session qui appelle.
const SESSION_KEY: &str = "__session";

#[derive(Clone)]
pub struct ProjectShareTool {
    store: Store,
    registry: ProfileRegistry,
}

/// Un partage validé, prêt à être montré puis appliqué.
#[derive(Debug, Clone)]
struct Plan {
    owner: String,
    project: Project,
    /// Les noms normalisés, ou `["*"]` ; sans le propriétaire.
    with: Vec<String>,
}

impl ProjectShareTool {
    pub fn new(store: Store, registry: ProfileRegistry) -> ProjectShareTool {
        ProjectShareTool { store, registry }
    }

    /// Contrôles de forme, de propriété et de registre, sans rien écrire. `Err` : ce que voit le modèle.
    fn plan(&self, args: &Value) -> Result<Plan, String> {
        let session = args
            .get(SESSION_KEY)
            .and_then(Value::as_str)
            .ok_or("this tool needs a session")?;
        let view = self
            .store
            .projects_view_blocking(session)
            .map_err(|_| "the projects could not be read".to_string())?;
        let (owner, source) = view.session.ok_or("unknown session")?;
        if matches!(source.as_str(), "cron" | "kanban") {
            return Err("a scheduled run cannot share projects: ask the user".into());
        }
        let reference = match args.get("project") {
            Some(Value::String(s)) if !s.trim().is_empty() => s.trim(),
            _ => {
                return Err(
                    "invalid arguments: `project` is required (its id or exact name)".into(),
                )
            }
        };
        let mut found: Vec<&Project> = view.projects.iter().filter(|p| p.id == reference).collect();
        if found.is_empty() {
            found = view
                .projects
                .iter()
                .filter(|p| p.name == reference)
                .collect();
        }
        let project = match found.as_slice() {
            [one] => (*one).clone(),
            [] => {
                return Err(format!(
                    "no project of the profile `{owner}` has that id or name; yours: {}",
                    list(&view.projects)
                ))
            }
            many => {
                return Err(format!(
                    "{} projects have that name; use the id: {}",
                    many.len(),
                    many.iter()
                        .map(|p| p.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            }
        };
        let raw = match args.get("profiles") {
            Some(Value::Array(a)) => a,
            _ => {
                return Err(
                    "invalid arguments: `profiles` is required (a list: names, [\"*\"] for every profile, [] to stop sharing)"
                        .into(),
                )
            }
        };
        let mut with: Vec<String> = Vec::new();
        for v in raw {
            let Value::String(name) = v else {
                return Err("invalid arguments: `profiles` holds names (strings)".into());
            };
            if name.trim() == SHARE_ALL {
                with = vec![SHARE_ALL.to_string()];
                break;
            }
            let canon = canonical_profile_name(name)
                .map_err(|_| format!("{:?} is not a profile name", name.trim()))?;
            if !self.registry.exists(&canon) {
                return Err(format!("the profile `{canon}` does not exist"));
            }
            if canon != owner && !with.contains(&canon) {
                with.push(canon);
            }
        }
        with.sort();
        Ok(Plan {
            owner,
            project,
            with,
        })
    }
}

fn list(projects: &[Project]) -> String {
    if projects.is_empty() {
        return "(none)".into();
    }
    projects
        .iter()
        .take(20)
        .map(|p| format!("{} ({})", p.id, p.name.chars().take(40).collect::<String>()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn who(with: &[String]) -> String {
    match with {
        [] => "nobody (private)".to_string(),
        [one] if one == SHARE_ALL => "EVERY profile".to_string(),
        many => many.join(", "),
    }
}

fn output(v: Value) -> ToolOutput {
    ToolOutput {
        content: v.to_string(),
        truncated: false,
    }
}

#[async_trait::async_trait]
impl Tool for ProjectShareTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": TOOL_NAME,
            "description": "Share one of YOUR profile's projects with other profiles. They see it in their project \
                 list and can open their own sessions in its folders; sessions and files are not shared and \
                 sharing grants no access to the folders. The user must approve. The list replaces the previous \
                 one: names of existing profiles, [\"*\"] for every profile, [] to stop sharing.",
            "parameters": {
                "type": "object",
                "properties": {
                    "project": {"type": "string", "description": "Id (p_…) or exact name of one of your projects."},
                    "profiles": {
                        "type": "array",
                        "items": {"type": "string"},
                        "description": "Profile names, or [\"*\"] for every profile; [] stops sharing."
                    }
                },
                "required": ["project", "profiles"],
                "additionalProperties": false
            }
        })
    }

    fn prepare_args(&self, session: &str, mut args: Value) -> Value {
        // The session that asks is set here and ALWAYS overwritten: the model cannot name another one.
        if let Some(o) = args.as_object_mut() {
            o.insert(SESSION_KEY.into(), json!(session));
        }
        args
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        // A call that fails the checks never gets a card: `call` reports the same error.
        let plan = self.plan(args).ok()?;
        let p = &plan.project;
        let mut lines = vec![format!("project_share {} ({})", p.name, p.id)];
        lines.push(format!("owner profile: {}", plan.owner));
        lines.extend(p.folders.iter().map(|f| format!("folder: {f}")));
        lines.push(format!("shared with now: {}", who(&p.shared_with)));
        lines.push(format!("shared with after: {}", who(&plan.with)));
        Some(ApprovalSpec {
            command: lines.join("\n"),
            description: "Share a project with other profiles: they see it and open their own sessions in its \
                          folders. Sessions stay private and no folder access is granted, not even to the \
                          project's shared workspace (that is a separate, explicit invitation)"
                .to_string(),
            pattern_key: format!("{TOOL_NAME}:{}", p.id),
            // Who sees a project is persistent: never remembered, never "always".
            allow_session: false,
            allow_permanent: false,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, ctx: ToolCtx, mut args: Value) -> Result<ToolOutput, String> {
        if let Some(o) = args.as_object_mut() {
            o.insert(SESSION_KEY.into(), json!(ctx.session_id));
        }
        // The checks read the store synchronously (the same code builds the card): off the runtime.
        let this = self.clone();
        let plan = tokio::task::spawn_blocking(move || this.plan(&args))
            .await
            .map_err(|_| "the project was not shared".to_string())??;
        let updated = self
            .store
            .set_project_shares(&plan.owner, &plan.project.id, plan.with)
            .await
            .map_err(|_| "the project was not shared".to_string())?;
        Ok(output(json!({
            "success": true,
            "project": updated.id,
            "shared_with": updated.shared_with,
            "message": "Sharing updated. The other profiles see the project; their sessions stay their own. Access to its shared workspace, if it has one, is a separate invitation."
        })))
    }
}
