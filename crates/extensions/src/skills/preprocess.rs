//! Commandes slash de skills et prétraitement du `SKILL.md` (`agent/skill_commands.py` et
//! `agent/skill_preprocessing.py` d'upstream).
//!
//! `/nom-du-skill [instruction]` : le message est remplacé par le contenu du skill et l'instruction.
//! `/a /b instruction` charge jusqu'à cinq skills d'un coup. Le prétraitement substitue
//! `${NEO_SKILL_DIR}` (chemin **relatif** `skills/<catégorie>/<nom>` : aucun chemin d'hôte)
//! et `${NEO_SESSION_ID}`.
//!
//! Écart assumé : pas d'exécution de `!`cmd`` à la lecture (upstream l'offre derrière une option) ;
//! le serveur n'exécute rien lors du chargement d'un skill, et le scan statique signale cette forme.

use std::collections::BTreeSet;

use super::catalog::{list_linked, read_regular};
use super::{SkillCatalog, SkillMeta, MAX_FILES_PER_SKILL, SKILL_MD_MAX_BYTES};

/// Skills chargés au plus par un message.
pub const MAX_STACKED: usize = 5;
/// Longueur maximale de l'instruction qui suit la commande (octets).
pub const MAX_INSTRUCTION_BYTES: usize = 32 * 1024;

/// Commandes natives, qu'un skill ne peut pas masquer (`skill_command_collision_note`).
pub const CORE_COMMANDS: &[&str] = &[
    "new",
    "reset",
    "clear",
    "branch",
    "fork",
    "model",
    "yolo",
    "help",
    "commands",
    "agents",
    "tasks",
    "approvals",
    "background",
    "bg",
    "btw",
    "compress",
    "compact",
    "debug",
    "goal",
    "personality",
    "reload-mcp",
    "reload-skills",
    "queue",
    "q",
    "retry",
    "rollback",
    "status",
    "steer",
    "s",
    "stop",
    "undo",
    "usage",
    "version",
    "skills",
    "skill",
    "config",
    "sessions",
    "profile",
    "profiles",
    "exit",
    "quit",
    "title",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommand {
    /// `/slug`, sans la barre.
    pub slug: String,
    pub name: String,
    pub description: String,
    /// The arguments expected, when it is a custom command that says so.
    pub hint: String,
}

impl From<crate::commands::Command> for SlashCommand {
    fn from(c: crate::commands::Command) -> SlashCommand {
        SlashCommand {
            slug: c.name.clone(),
            name: c.name,
            description: c.description,
            hint: c.hint,
        }
    }
}

/// `Foo Bar` -> `foo-bar` (caractères hors `[\w-]` retirés, tirets répétés réduits).
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        let c = if c == ' ' || c == '_' { '-' } else { c };
        if c == '-' || c.is_alphanumeric() {
            if c == '-' && out.ends_with('-') {
                continue;
            }
            out.push(c);
        }
    }
    out.trim_matches('-').to_owned()
}

/// Les commandes des skills du catalogue (déjà filtré sur les skills activés). Un nom qui se
/// réduit à une commande native est écarté (le skill reste chargeable par `skill_view`) ; en cas
/// de même `slug`, le premier gagne. Trié par slug.
pub fn commands(catalog: &SkillCatalog) -> Vec<SlashCommand> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for s in catalog.skills() {
        let slug = slugify(&s.name);
        if slug.is_empty() || CORE_COMMANDS.contains(&slug.as_str()) || !seen.insert(slug.clone()) {
            continue;
        }
        let description = if s.description.is_empty() {
            format!("Invoke the {} skill", s.name)
        } else {
            s.description.chars().take(200).collect()
        };
        out.push(SlashCommand {
            slug,
            name: s.name.clone(),
            description,
            hint: String::new(),
        });
    }
    out.sort_by(|a, b| a.slug.cmp(&b.slug));
    out
}

/// `typed` (sans barre) -> commande : orthographe exacte, puis `_` lu comme `-`.
pub fn resolve<'a>(cmds: &'a [SlashCommand], typed: &str) -> Option<&'a SlashCommand> {
    if typed.is_empty() {
        return None;
    }
    let exact = typed.to_lowercase();
    let dashed = typed.replace('_', "-").to_lowercase();
    cmds.iter()
        .find(|c| c.slug == exact)
        .or_else(|| cmds.iter().find(|c| c.slug == dashed))
}

/// Un message commence-t-il par une commande de skill ? Rend `(commande, reste)` ; le reste peut
/// commencer par d'autres commandes de skills (voir [`split_stacked`]).
pub fn parse_leading<'a>(
    cmds: &'a [SlashCommand],
    text: &'a str,
) -> Option<(&'a SlashCommand, &'a str)> {
    let t = text.trim_start();
    let body = t.strip_prefix('/')?;
    let (token, rest) = match body.find(char::is_whitespace) {
        Some(i) => (&body[..i], &body[i..]),
        None => (body, ""),
    };
    let cmd = resolve(cmds, token)?;
    Some((cmd, rest.trim_start()))
}

/// Consomme d'autres `/skill` en tête de `rest` (au plus `MAX_STACKED - 1`) ; s'arrête au premier
/// jeton qui n'est pas une commande de skill, ou répété : il commence l'instruction.
pub fn split_stacked<'a>(
    cmds: &'a [SlashCommand],
    first: &'a SlashCommand,
    rest: &'a str,
) -> (Vec<&'a SlashCommand>, &'a str) {
    let mut keys: Vec<&SlashCommand> = vec![first];
    let mut remaining = rest;
    while keys.len() < MAX_STACKED {
        let t = remaining.trim_start();
        let Some(body) = t.strip_prefix('/') else {
            break;
        };
        let (token, tail) = match body.find(char::is_whitespace) {
            Some(i) => (&body[..i], &body[i..]),
            None => (body, ""),
        };
        match resolve(cmds, token) {
            Some(c) if !keys.iter().any(|k| k.slug == c.slug) => {
                keys.push(c);
                remaining = tail;
            }
            _ => break,
        }
    }
    (keys, remaining.trim())
}

/// Valeurs des variables d'un skill.
pub struct Vars<'a> {
    /// Chemin **relatif** du dossier du skill (`skills/cat/nom`).
    pub skill_dir: Option<&'a str>,
    pub session_id: Option<&'a str>,
}

/// Remplace `${NEO_SKILL_DIR}` et `${NEO_SESSION_ID}` ; une variable sans valeur reste
/// telle quelle (l'auteur la voit). Rien d'autre n'est substitué : pas d'environnement, pas de
/// `${…}` quelconque, pas d'exécution. Un seul passage : une valeur substituée n'est pas relue.
pub fn substitute(content: &str, vars: &Vars<'_>) -> String {
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let replaced = [
            ("NEO_SKILL_DIR}", vars.skill_dir),
            ("NEO_SESSION_ID}", vars.session_id),
        ]
        .into_iter()
        .find_map(|(name, value)| after.strip_prefix(name).zip(value));
        match replaced {
            Some((tail, value)) => {
                out.push_str(value);
                rest = tail;
            }
            None => {
                out.push_str("${");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn skill_dir_rel(meta: &SkillMeta) -> String {
    meta.rel_path
        .strip_suffix("/SKILL.md")
        .unwrap_or(&meta.rel_path)
        .to_owned()
}

/// Un skill prêt à être injecté : sa section du message.
fn block(
    meta: &SkillMeta,
    note: &str,
    session_id: Option<&str>,
    template_vars: bool,
) -> Option<String> {
    let raw = read_regular(&meta.dir.join("SKILL.md"), SKILL_MD_MAX_BYTES).ok()?;
    let dir_rel = skill_dir_rel(meta);
    let content = if template_vars {
        substitute(
            &raw,
            &Vars {
                skill_dir: Some(&dir_rel),
                session_id,
            },
        )
    } else {
        raw
    };
    let mut parts = vec![note.to_owned(), String::new(), content.trim().to_owned()];
    let (files, _) = list_linked(&meta.dir, MAX_FILES_PER_SKILL.min(50));
    let all: Vec<String> = files.values().flatten().cloned().collect();
    if !all.is_empty() {
        parts.push(String::new());
        parts.push(
            "[This skill has supporting files (paths relative to the skill directory):]".into(),
        );
        parts.extend(all.iter().map(|f| format!("- {f}")));
        parts.push(format!(
            "\nLoad any of them with skill_view(name=\"{}\", file_path=\"<path>\").",
            meta.name
        ));
    }
    Some(parts.join("\n"))
}

const SINGLE_INSTRUCTION: &str =
    "The user has provided the following instruction alongside the skill invocation: ";

/// Le message d'une invocation `/skill [instruction]`. `None` si le skill est illisible.
pub fn build_invocation(
    meta: &SkillMeta,
    instruction: &str,
    session_id: Option<&str>,
    template_vars: bool,
) -> Option<String> {
    let note = format!(
        "[IMPORTANT: The user has invoked the \"{}\" skill, indicating they want you to follow its \
         instructions. The full skill content is loaded below.]",
        meta.name
    );
    let mut msg = block(meta, &note, session_id, template_vars)?;
    let instruction = clip(instruction);
    if !instruction.is_empty() {
        msg.push_str(&format!("\n\n{SINGLE_INSTRUCTION}{instruction}"));
    }
    Some(msg)
}

fn clip(s: &str) -> String {
    let s = s.trim();
    if s.len() <= MAX_INSTRUCTION_BYTES {
        return s.to_owned();
    }
    let mut end = MAX_INSTRUCTION_BYTES;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

/// Résultat d'une invocation empilée.
pub struct Stacked {
    pub message: String,
    pub loaded: Vec<String>,
    pub missing: Vec<String>,
}

/// Le message d'une invocation empilée (`/a /b instruction`) : un en-tête, puis un bloc par skill.
/// `None` si aucun skill n'a pu être chargé.
pub fn build_stacked(
    catalog: &SkillCatalog,
    cmds: &[&SlashCommand],
    instruction: &str,
    session_id: Option<&str>,
    template_vars: bool,
) -> Option<Stacked> {
    let mut loaded = Vec::new();
    let mut missing = Vec::new();
    let mut blocks = Vec::new();
    for c in cmds {
        let found = catalog.get(&c.name).and_then(|meta| {
            block(
                meta,
                &format!(
                    "[Loaded as part of the stacked skill invocation \"{}\".]",
                    meta.name
                ),
                session_id,
                template_vars,
            )
        });
        match found {
            Some(b) => {
                loaded.push(c.name.clone());
                blocks.push(b);
            }
            None => missing.push(c.slug.clone()),
        }
    }
    if blocks.is_empty() {
        return None;
    }
    let typed: Vec<String> = cmds.iter().map(|c| format!("/{}", c.slug)).collect();
    let mut header = vec![
        format!(
            "[IMPORTANT: The user has invoked the \"{}\" stacked skill bundle, loading {} skills together. \
             Treat every skill below as active guidance for this turn.]",
            typed.join(" "),
            loaded.len()
        ),
        String::new(),
        format!("Skills loaded: {}", loaded.join(", ")),
    ];
    if !missing.is_empty() {
        header.push(format!("Skills missing (skipped): {}", missing.join(", ")));
    }
    let instruction = clip(instruction);
    if !instruction.is_empty() {
        header.push(String::new());
        header.push(format!("User instruction: {instruction}"));
    }
    let mut parts = vec![header.join("\n")];
    parts.extend(blocks);
    Some(Stacked {
        message: parts.join("\n\n"),
        loaded,
        missing,
    })
}
