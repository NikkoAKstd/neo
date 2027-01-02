//! `profile_create` et `profile_update` : l'agent propose un nouveau profil (« bot ») ou la
//! modification d'un profil existant (persona, description, modèle).
//!
//! Un profil porte une persona (`SOUL.md`) ajoutée à l'invite système de ses sessions et choisit
//! un modèle parmi ceux de la configuration. Garde-fous :
//! - **opt-in** (`profiles.agent_create`), jamais pour un run cron ni un sous-agent ;
//! - une carte d'approbation montre **tout** ce qui sera écrit, sans pouvoir être mémorisée ni
//!   « toujours autorisée » ;
//! - rien de plus qu'un profil n'a déjà : nom, modèle déclaré, persona, description, nom d'affichage.
//!   Pas d'identifiants, pas de réglage de sécurité ;
//! - la description est marquée `description_auto` (l'app la montre « à relire ») ;
//! - mêmes validations que l'API REST, filtre de menace de la mémoire sur le texte, nombre de profils borné ;
//! - `profile_create` ne remplace jamais un profil existant, et aucun des deux n'en choisit un : une
//!   personne sélectionne le profil ;
//! - `profile_update` ne touche ni au profil `default` (sa persona est celle de toutes les sessions
//!   existantes), ni aux identifiants, ni aux droits : seulement persona, description et modèle.

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use neo_extensions::memory::threat_findings;
use neo_store::profiles::{NewProfile, ProfileRegistry, RegistryError};
use serde_json::{json, Value};

pub const TOOL_NAME: &str = "profile_create";
/// Plus strict que le registre (32 Kio) : la carte montre tout et doit tenir en entier.
pub const SOUL_MAX_BYTES: usize = 4 * 1024;
pub const DESCRIPTION_MAX_CHARS: usize = 300;
pub const DISPLAY_NAME_MAX_CHARS: usize = 60;

pub struct ProfileCreateTool {
    registry: ProfileRegistry,
    /// Noms de modèles déclarés dans la configuration racine.
    models: Vec<String>,
}

impl ProfileCreateTool {
    pub fn new(registry: ProfileRegistry, models: Vec<String>) -> ProfileCreateTool {
        ProfileCreateTool { registry, models }
    }

    /// Contrôles de forme, de contenu et de registre, sans rien écrire. `Err` : ce que voit le modèle.
    pub fn check(&self, args: &Value) -> Result<NewProfile, String> {
        let get = |k: &str| -> Result<Option<String>, String> {
            match args.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
                Some(_) => Err(format!("invalid arguments: `{k}` must be a string")),
            }
        };
        let name = get("name")?.ok_or("invalid arguments: `name` is required")?;
        let display_name = get("display_name")?;
        let description = get("description")?;
        let soul = get("soul")?;
        let model = get("model")?;
        let one_line = |what: &str, v: &Option<String>, max: usize| -> Result<(), String> {
            match v {
                Some(t) if t.chars().count() > max || t.chars().any(char::is_control) => Err(
                    format!("invalid {what}: at most {max} characters, on one line"),
                ),
                _ => Ok(()),
            }
        };
        one_line("display_name", &display_name, DISPLAY_NAME_MAX_CHARS)?;
        one_line("description", &description, DESCRIPTION_MAX_CHARS)?;
        if let Some(s) = &soul {
            if let Some(why) = crate::backup::secret_in(s) {
                return Err(why);
            }
            if s.len() > SOUL_MAX_BYTES {
                return Err(format!(
                    "soul too long ({} bytes, at most {SOUL_MAX_BYTES}): keep the essentials",
                    s.len()
                ));
            }
            if s.chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
            {
                return Err("invalid soul: control characters other than newline and tab".into());
            }
        }
        let findings: Vec<&str> = [&display_name, &description, &soul]
            .into_iter()
            .flatten()
            .flat_map(|t| threat_findings(t))
            .collect();
        if !findings.is_empty() {
            return Err(format!(
                "refused by the safety filter ({}): rewrite the text without those patterns",
                findings.join(", ")
            ));
        }
        let new = NewProfile {
            name,
            display_name,
            description,
            soul,
            default_model: model,
            // The agent wrote it: the app shows it as « to review ».
            description_auto: true,
        };
        self.registry
            .check_new(&new, &self.models)
            .map_err(|e| match e {
                RegistryError::Invalid(m) if m.starts_with("unknown model") => {
                    format!("{m}; available: {}", self.models.join(", "))
                }
                other => other.to_string(),
            })?;
        Ok(new)
    }
}

fn output(v: Value) -> ToolOutput {
    ToolOutput {
        content: v.to_string(),
        truncated: false,
    }
}

#[async_trait::async_trait]
impl Tool for ProfileCreateTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": TOOL_NAME,
            "description": format!(
                "Propose a new profile (a bot with its own persona and default model). The user must approve \
                 everything shown, and chooses the profile themselves: you cannot switch to it. It never \
                 replaces an existing profile and carries no credentials. Declared models: {}.",
                self.models.join(", ")
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "Lowercase letters, digits, '-' or '_', at most 64 characters."},
                    "display_name": {"type": "string", "description": format!("Shown in the app, at most {DISPLAY_NAME_MAX_CHARS} characters.")},
                    "description": {"type": "string", "description": format!("What this profile is for, one line, at most {DESCRIPTION_MAX_CHARS} characters.")},
                    "soul": {"type": "string", "description": format!("Persona added to the system prompt of its sessions, at most {SOUL_MAX_BYTES} bytes.")},
                    "model": {"type": "string", "enum": self.models, "description": "Default model of the profile."}
                },
                "required": ["name"],
                "additionalProperties": false
            }
        })
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        // A call that fails the checks never gets a card: `call` reports the error.
        let new = self.check(args).ok()?;
        let name = neo_store::profile::canonical_profile_name(&new.name).ok()?;
        let mut lines = vec![format!("profile_create {name}")];
        lines.push(format!(
            "model: {}",
            new.default_model.as_deref().unwrap_or("(the root's)")
        ));
        if let Some(d) = &new.display_name {
            lines.push(format!("display name: {d}"));
        }
        if let Some(d) = &new.description {
            lines.push(format!("description: {d}"));
        }
        if let Some(s) = &new.soul {
            lines.push("persona (added to the system prompt of its sessions):".into());
            lines.extend(s.lines().map(|l| format!("│ {l}")));
        }
        Some(ApprovalSpec {
            command: lines.join("\n"),
            description: "Create a profile. You choose when to use it; it adds nothing to your other sessions"
                .to_string(),
            pattern_key: format!("{TOOL_NAME}:{name}"),
            // A profile is persistent: never remembered, never "always".
            allow_session: false,
            allow_permanent: false,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, _ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let new = self.check(&args)?;
        let registry = self.registry.clone();
        let models = self.models.clone();
        let created = tokio::task::spawn_blocking(move || registry.create(new, &models))
            .await
            .map_err(|_| "the profile was not created".to_string())?
            .map_err(|e| format!("the profile was not created: {e}"))?;
        Ok(output(json!({
            "success": true,
            "name": created.name,
            "model": created.default_model,
            "message": "Profile created. The user chooses it for new sessions; you cannot switch to it."
        })))
    }
}

// --- profile_update -------------------------------------------------------

pub const UPDATE_TOOL_NAME: &str = "profile_update";

/// Modification validée, prête à être montrée puis appliquée.
#[derive(Debug, Clone)]
pub struct ProfileChange {
    pub name: String,
    pub description: Option<String>,
    pub soul: Option<String>,
    pub model: Option<String>,
}

pub struct ProfileUpdateTool {
    registry: ProfileRegistry,
    models: Vec<String>,
}

impl ProfileUpdateTool {
    pub fn new(registry: ProfileRegistry, models: Vec<String>) -> ProfileUpdateTool {
        ProfileUpdateTool { registry, models }
    }

    /// Contrôles de forme, de contenu et de registre, sans rien écrire. `Err` : ce que voit le modèle.
    pub fn check(&self, args: &Value) -> Result<ProfileChange, String> {
        let get = |k: &str| -> Result<Option<String>, String> {
            match args.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
                Some(_) => Err(format!("invalid arguments: `{k}` must be a string")),
            }
        };
        let raw = get("name")?.ok_or("invalid arguments: `name` is required")?;
        let description = get("description")?;
        let soul = get("soul")?;
        let model = get("model")?;
        if description.is_none() && soul.is_none() && model.is_none() {
            return Err(
                "invalid arguments: give at least one of `soul`, `description`, `model`".into(),
            );
        }
        let name = neo_store::profile::canonical_profile_name(&raw).map_err(|e| e.to_string())?;
        if name == neo_store::profile::DEFAULT_PROFILE {
            return Err(
                "the built-in profile `default` cannot be changed by the agent: ask the user"
                    .into(),
            );
        }
        if let Some(d) = &description {
            if d.chars().count() > DESCRIPTION_MAX_CHARS || d.chars().any(char::is_control) {
                return Err(format!(
                    "invalid description: at most {DESCRIPTION_MAX_CHARS} characters, on one line"
                ));
            }
        }
        if let Some(s) = &soul {
            if let Some(why) = crate::backup::secret_in(s) {
                return Err(why);
            }
            if s.len() > SOUL_MAX_BYTES {
                return Err(format!(
                    "soul too long ({} bytes, at most {SOUL_MAX_BYTES}): keep the essentials",
                    s.len()
                ));
            }
            if s.chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
            {
                return Err("invalid soul: control characters other than newline and tab".into());
            }
        }
        let findings: Vec<&str> = [&description, &soul]
            .into_iter()
            .flatten()
            .flat_map(|t| threat_findings(t))
            .collect();
        if !findings.is_empty() {
            return Err(format!(
                "refused by the safety filter ({}): rewrite the text without those patterns",
                findings.join(", ")
            ));
        }
        if !self.registry.exists(&name) {
            return Err(format!("profile {name:?} does not exist"));
        }
        if let Some(m) = &model {
            if !self.models.iter().any(|k| k == m) {
                return Err(format!(
                    "unknown model {m:?}; available: {}",
                    self.models.join(", ")
                ));
            }
        }
        Ok(ProfileChange {
            name,
            description,
            soul,
            model,
        })
    }
}

/// Above this, the two texts are shown one after the other instead of compared line by line.
const DIFF_CELLS: usize = 4_000_000;

/// `old` against `new`, one line each: `- ` removed, `+ ` added, `  ` kept.
fn line_diff(old: &str, new: &str) -> Vec<String> {
    let clean = |l: &str| l.replace(|c: char| c.is_control() && c != '\t', "\u{fffd}");
    let a: Vec<String> = old.lines().map(clean).collect();
    let b: Vec<String> = new.lines().map(clean).collect();
    let (n, m) = (a.len(), b.len());
    // `common[i][j]`: lines that `a[i..]` and `b[j..]` can keep.
    let mut common = Vec::new();
    if n.saturating_mul(m) <= DIFF_CELLS {
        common = vec![vec![0u32; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                common[i][j] = if a[i] == b[j] {
                    common[i + 1][j + 1] + 1
                } else {
                    common[i + 1][j].max(common[i][j + 1])
                };
            }
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n || j < m {
        if !common.is_empty() && i < n && j < m && a[i] == b[j] {
            out.push(format!("  {}", a[i]));
            (i, j) = (i + 1, j + 1);
        } else if i < n && (common.is_empty() || j == m || common[i + 1][j] >= common[i][j + 1]) {
            out.push(format!("- {}", a[i]));
            i += 1;
        } else {
            out.push(format!("+ {}", b[j]));
            j += 1;
        }
    }
    out
}

#[async_trait::async_trait]
impl Tool for ProfileUpdateTool {
    fn name(&self) -> &str {
        UPDATE_TOOL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": UPDATE_TOOL_NAME,
            "description": format!(
                "Propose a change to an existing profile (not `default`): its persona, description and/or default \
                 model. The user must approve everything shown. Each field you give REPLACES the current value; \
                 omit a field to keep it. It carries no credentials and no permissions. Declared models: {}.",
                self.models.join(", ")
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "The existing profile to change."},
                    "description": {"type": "string", "description": format!("New one-line description, at most {DESCRIPTION_MAX_CHARS} characters.")},
                    "soul": {"type": "string", "description": format!("New persona (replaces the whole current one), at most {SOUL_MAX_BYTES} bytes.")},
                    "model": {"type": "string", "enum": self.models, "description": "New default model of the profile."}
                },
                "required": ["name"],
                "additionalProperties": false
            }
        })
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        let ch = self.check(args).ok()?;
        let current = self.registry.get(&ch.name).ok()?;
        let mut lines = vec![format!("profile_update {}", ch.name)];
        if let Some(m) = &ch.model {
            lines.push(format!(
                "model: {} → {m}",
                current.default_model.as_deref().unwrap_or("(the root's)")
            ));
        }
        if let Some(d) = &ch.description {
            let old = match current.meta.description.as_str() {
                "" => "(none)",
                t => t,
            };
            lines.push(format!("description: {old} → {d}"));
        }
        if let Some(s) = &ch.soul {
            let old = self.registry.soul(&ch.name).unwrap_or_default();
            lines.push(
                "persona REPLACED, new text added to the system prompt of its sessions (- removed, + added):"
                    .to_string(),
            );
            lines.extend(line_diff(&old, s));
        }
        Some(ApprovalSpec {
            command: lines.join("\n"),
            description:
                "Change a profile. Its next sessions use the new values; open sessions keep theirs"
                    .to_string(),
            pattern_key: format!("{UPDATE_TOOL_NAME}:{}", ch.name),
            // A profile is persistent: never remembered, never "always".
            allow_session: false,
            allow_permanent: false,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, _ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let ch = self.check(&args)?;
        let registry = self.registry.clone();
        let models = self.models.clone();
        let name = ch.name.clone();
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            // The step most likely to be refused (model, `models.allowed`) goes first.
            if let Some(m) = &ch.model {
                registry
                    .set_default_model(&ch.name, Some(m), &models)
                    .map_err(|e| e.to_string())?;
            }
            if let Some(d) = &ch.description {
                // Written by the agent: shown « to review » in the app.
                registry
                    .set_auto_description(&ch.name, d)
                    .map_err(|e| e.to_string())?;
            }
            if let Some(s) = &ch.soul {
                registry.set_soul(&ch.name, s).map_err(|e| e.to_string())?;
            }
            Ok(())
        })
        .await
        .map_err(|_| "the profile was not changed".to_string())?
        .map_err(|e| format!("the profile was not (fully) changed: {e}"))?;
        Ok(output(json!({
            "success": true,
            "name": name,
            "message": "Profile updated. New sessions of this profile use it; the user chooses the profile."
        })))
    }
}

#[cfg(test)]
mod diff_tests {
    use super::line_diff;

    #[test]
    fn the_card_says_what_is_removed_and_added() {
        assert_eq!(
            line_diff(
                "Be kind.\nBe brief.\nSign.",
                "Be kind.\nBe thorough.\nSign."
            ),
            ["  Be kind.", "- Be brief.", "+ Be thorough.", "  Sign."]
        );
        assert_eq!(line_diff("", "a"), ["+ a"]);
        assert_eq!(line_diff("a\u{1b}[2J", ""), ["- a\u{fffd}[2J"]);
    }
}
