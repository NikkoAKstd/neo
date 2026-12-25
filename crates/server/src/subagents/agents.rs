//! Agents personnalisés : des fichiers Markdown `<home>/agents/<nom>.md` que `delegate_task` peut
//! nommer (`agent: "reviewer"`). Un agent est un sous-agent préréglé : un rôle (le corps du fichier,
//! ajouté au prompt système du sous-agent), des jeux d'outils plus étroits et, au besoin, un autre
//! modèle. Un agent ne peut que RETRANCHER des outils (jamais en ajouter) ; l'approbation, le
//! plancher et les politiques du profil s'appliquent comme à tout sous-agent.
//!
//! ```text
//! ---
//! name: reviewer              # défaut : le nom du fichier ; [a-z0-9_-], 40 caractères au plus
//! description: Relit un diff sans rien modifier
//! tools: [file, web]          # read, file, terminal, web, search (défaut : tous)
//! model: fast                 # un modèle déclaré dans config.yaml (défaut : celui des sous-agents)
//! max_rounds: 8               # tours d'outils au plus par tour (défaut : delegation.max_rounds)
//! ---
//! Tu es un relecteur exigeant. …
//! ```

use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::registry::CHILD_TOOLSETS;

/// Sous-dossier du dossier de données.
pub const DIR: &str = "agents";
/// Fichiers lus au plus, taille maximale d'un fichier et du prompt gardé.
pub const MAX_AGENTS: usize = 32;
const MAX_FILE_BYTES: usize = 16 * 1024;
pub const MAX_PROMPT_BYTES: usize = 8 * 1024;
const MAX_NAME: usize = 40;
const MAX_DESCRIPTION: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDef {
    pub name: String,
    pub description: String,
    /// `None` : tous les jeux d'outils d'un sous-agent.
    pub toolsets: Option<Vec<String>>,
    pub model: Option<String>,
    /// Tours d'outils au plus par tour du sous-agent (défaut : `delegation.max_rounds`, jamais plus).
    pub max_rounds: Option<usize>,
    /// Le rôle, ajouté au prompt système du sous-agent.
    pub prompt: String,
    pub path: PathBuf,
}

/// Les agents lus, et ce qui a empêché d'en lire d'autres (`fichier : raison`).
#[derive(Debug, Default)]
pub struct Loaded {
    pub agents: Vec<AgentDef>,
    pub problems: Vec<String>,
}

#[derive(Deserialize, Default)]
struct Header {
    name: Option<String>,
    description: Option<String>,
    tools: Option<Names>,
    model: Option<String>,
    max_rounds: Option<i64>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Names {
    Many(Vec<String>),
    One(String),
}

impl Names {
    fn list(self) -> Vec<String> {
        match self {
            Names::Many(v) => v,
            Names::One(s) => s.split(',').map(str::to_owned).collect(),
        }
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
    }
}

fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= MAX_NAME
        && n.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Sépare l'en-tête YAML du corps. Sans `---` initial : un en-tête vide.
fn split(text: &str) -> Result<(Header, &str), String> {
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return Ok((Header::default(), text));
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            let parsed: Option<Header> = serde_saphyr::from_str(&rest[..offset])
                .map_err(|e| format!("invalid frontmatter: {e}"))?;
            return Ok((parsed.unwrap_or_default(), &rest[offset + line.len()..]));
        }
        offset += line.len();
    }
    Err("unterminated frontmatter".into())
}

/// Un fichier d'agent. `stem` : le nom du fichier sans `.md`.
pub fn parse(stem: &str, text: &str, path: &Path) -> Result<AgentDef, String> {
    if text.len() > MAX_FILE_BYTES {
        return Err(format!("larger than {MAX_FILE_BYTES} bytes"));
    }
    if text.contains('\0') {
        return Err("contains a NUL byte".into());
    }
    let (h, body) = split(text)?;
    let name = h.name.unwrap_or_else(|| stem.to_owned());
    if !valid_name(&name) {
        return Err(format!(
            "name {name:?} must be 1-{MAX_NAME} characters of a-z, 0-9, - and _"
        ));
    }
    let toolsets = match h.tools.map(Names::list) {
        None => None,
        Some(v) if v.is_empty() => None,
        Some(v) => {
            if let Some(bad) = v
                .iter()
                .find(|n| !CHILD_TOOLSETS.iter().any(|(k, _)| k == n))
            {
                return Err(format!(
                    "unknown toolset {:?} (use read, file, terminal, web or search)",
                    bad.chars().take(30).collect::<String>()
                ));
            }
            Some(v)
        }
    };
    let max_rounds = match h.max_rounds {
        None => None,
        Some(n) if (1..=neo_core::MAX_TOOL_ROUNDS as i64).contains(&n) => Some(n as usize),
        Some(_) => {
            return Err(format!(
                "max_rounds must be between 1 and {}",
                neo_core::MAX_TOOL_ROUNDS
            ))
        }
    };
    let prompt = body.trim();
    if prompt.is_empty() {
        return Err("the body (the agent's role) is empty".into());
    }
    if prompt.len() > MAX_PROMPT_BYTES {
        return Err(format!("the role is larger than {MAX_PROMPT_BYTES} bytes"));
    }
    let description = h
        .description
        .map(|d| d.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| {
            prompt
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(80)
                .collect()
        });
    Ok(AgentDef {
        name,
        description: description.chars().take(MAX_DESCRIPTION).collect(),
        toolsets,
        model: h
            .model
            .map(|m| m.trim().to_owned())
            .filter(|m| !m.is_empty()),
        max_rounds,
        prompt: prompt.to_owned(),
        path: path.to_owned(),
    })
}

/// Les agents d'un profil : ceux de `<home>/agents`, puis ceux de `<dossier du profil>/agents`, qui
/// remplacent un agent global du même nom. `default` n'a que les globaux.
pub fn load_scoped(home: &Path, profile: &str) -> Loaded {
    let mut all = load(home);
    if profile.is_empty() || profile == "default" {
        return all;
    }
    let dir = neo_store::profiles::ProfileRegistry::new(home).dir(profile);
    let own = load(&dir);
    for a in own.agents {
        all.agents.retain(|g| g.name != a.name);
        all.agents.push(a);
    }
    all.problems
        .extend(own.problems.into_iter().map(|p| format!("{profile}/{p}")));
    all.agents.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

/// Tous les agents de `<home>/agents`, par nom. Un fichier illisible ou invalide est signalé, pas
/// fatal ; un lien symbolique n'est pas suivi ; un nom en double garde le premier (ordre des noms).
pub fn load(home: &Path) -> Loaded {
    let dir = home.join(DIR);
    let mut out = Loaded::default();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return out;
    };
    let mut files: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .collect();
    files.sort();
    for path in files {
        let file = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        if out.agents.len() >= MAX_AGENTS {
            out.problems
                .push(format!("{file}: more than {MAX_AGENTS} agents, ignored"));
            continue;
        }
        let stem = path
            .file_stem()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                out.problems.push(format!("{file}: {e}"));
                continue;
            }
        };
        match parse(&stem, &text, &path) {
            Ok(def) if out.agents.iter().any(|a| a.name == def.name) => {
                out.problems
                    .push(format!("{file}: name {:?} is already taken", def.name));
            }
            Ok(def) => out.agents.push(def),
            Err(e) => out.problems.push(format!("{file}: {e}")),
        }
    }
    out.agents.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Les jeux d'outils effectifs d'une tâche : ceux de l'agent, réduits par ceux de la tâche.
pub fn narrow(agent: Option<&Vec<String>>, task: Option<&Vec<String>>) -> Option<Vec<String>> {
    match (agent, task) {
        (None, None) => None,
        (Some(a), None) => Some(a.clone()),
        (None, Some(t)) => Some(t.clone()),
        (Some(a), Some(t)) => Some(a.iter().filter(|n| t.contains(n)).cloned().collect()),
    }
}

/// Le gabarit d'un nouvel agent (`neo agents new`).
pub fn template(name: &str) -> String {
    format!(
        "---\ndescription: One line the main agent reads to decide when to use {name}\n\
         tools: [file, web]   # read, file, terminal, web, search (default: all)\n\
         # model: a-model-declared-in-config.yaml\n\
         # max_rounds: 8\n\
         ---\nYou are {name}. Say here what this agent does, how it works and what its final summary must contain.\n"
    )
}

/// Crée `<dossier>/agents/<name>.md` depuis le gabarit, sans écraser. Rend le chemin.
pub fn create(home: &Path, name: &str) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err(format!(
            "name {name:?} must be 1-{MAX_NAME} characters of a-z, 0-9, - and _"
        ));
    }
    let dir = home.join(DIR);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{name}.md"));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                format!("{} already exists", path.display())
            } else {
                e.to_string()
            }
        })?;
    std::io::Write::write_all(&mut f, template(name).as_bytes()).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Valide le texte d'un agent (même règles que la lecture) : rend la définition ou la raison.
pub fn validate(name: &str, text: &str) -> Result<AgentDef, String> {
    if !valid_name(name) {
        return Err(format!(
            "name {name:?} must be 1-{MAX_NAME} characters of a-z, 0-9, - and _"
        ));
    }
    let def = parse(name, text, Path::new(&format!("{name}.md")))?;
    if def.name != name {
        return Err(format!(
            "the `name` key ({:?}) must match the file name ({name:?})",
            def.name
        ));
    }
    Ok(def)
}

/// Écrit (ou remplace) `<dossier>/agents/<name>.md` après validation. Au plus [`MAX_AGENTS`].
pub fn save(dir: &Path, name: &str, text: &str) -> Result<(), String> {
    validate(name, text)?;
    let agents = dir.join(DIR);
    std::fs::create_dir_all(&agents).map_err(|e| e.to_string())?;
    let path = agents.join(format!("{name}.md"));
    if !path.exists() && load(dir).agents.len() >= MAX_AGENTS {
        return Err(format!("at most {MAX_AGENTS} agents"));
    }
    let tmp = agents.join(format!(".{name}.md.tmp"));
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// Supprime `<dossier>/agents/<name>.md`. `Ok(false)` : il n'existait pas.
pub fn remove(dir: &Path, name: &str) -> Result<bool, String> {
    if !valid_name(name) {
        return Err("invalid agent name".into());
    }
    match std::fs::remove_file(dir.join(DIR).join(format!("{name}.md"))) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

/// Le texte brut de `<dossier>/agents/<name>.md`.
pub fn read_text(dir: &Path, name: &str) -> Option<String> {
    if !valid_name(name) {
        return None;
    }
    std::fs::read_to_string(dir.join(DIR).join(format!("{name}.md"))).ok()
}

/// Le texte qui décrit les agents au modèle (dans la description de `delegate_task`).
pub fn catalog(agents: &[AgentDef]) -> String {
    agents
        .iter()
        .map(|a| format!("{}: {}", a.name, a.description))
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p() -> PathBuf {
        PathBuf::from("x.md")
    }

    #[test]
    fn save_validates_then_writes_and_remove_deletes() {
        let d = std::env::temp_dir().join(format!("agents-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let ok = "---\ndescription: Reads a diff\ntools: [file]\n---\nYou review.\n";
        assert!(save(&d, "reviewer", ok).is_ok());
        assert_eq!(load(&d).agents.len(), 1);
        assert_eq!(read_text(&d, "reviewer").as_deref(), Some(ok));
        // Invalid: nothing is written, the name must match the file.
        assert!(save(&d, "bad", "---\ntools: [nope]\n---\nx").is_err());
        assert!(save(&d, "other", "---\nname: reviewer\n---\nx").is_err());
        assert!(save(&d, "../x", ok).is_err());
        assert_eq!(load(&d).agents.len(), 1);
        assert_eq!(remove(&d, "reviewer"), Ok(true));
        assert_eq!(remove(&d, "reviewer"), Ok(false));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_full_file_parses() {
        let t = "---\nname: reviewer\ndescription: Reads a diff\ntools: [file, web]\nmodel: fast\n---\nYou review.\n";
        let a = parse("whatever", t, &p()).unwrap();
        assert_eq!(a.name, "reviewer");
        assert_eq!(a.toolsets, Some(vec!["file".into(), "web".into()]));
        assert_eq!(a.model.as_deref(), Some("fast"));
        assert_eq!(a.prompt, "You review.");
    }

    #[test]
    fn the_file_name_is_the_default_and_tools_may_be_a_comma_list() {
        let a = parse("scout", "---\ntools: file, search\n---\nLook around.", &p()).unwrap();
        assert_eq!(a.name, "scout");
        assert_eq!(
            a.toolsets.as_deref(),
            Some(&["file".to_owned(), "search".to_owned()][..])
        );
        let bare = parse("plain", "Just a role.", &p()).unwrap();
        assert_eq!(bare.toolsets, None);
        assert_eq!(bare.description, "Just a role.");
    }

    #[test]
    fn bad_files_are_refused_with_a_reason() {
        assert!(parse("Bad Name", "role", &p())
            .unwrap_err()
            .contains("name"));
        assert!(parse("a", "---\ntools: [rocket]\n---\nrole", &p())
            .unwrap_err()
            .contains("toolset"));
        assert!(parse("a", "---\nname: a\n---\n", &p())
            .unwrap_err()
            .contains("empty"));
        assert!(parse("a", "---\nname: a\nrole", &p())
            .unwrap_err()
            .contains("unterminated"));
        assert!(parse("a", &"x".repeat(MAX_FILE_BYTES + 1), &p()).is_err());
    }

    #[test]
    fn max_rounds_is_bounded_and_the_template_parses() {
        let a = parse("a", "---\nmax_rounds: 5\n---\nrole", &p()).unwrap();
        assert_eq!(a.max_rounds, Some(5));
        for bad in ["0", "999", "-1"] {
            assert!(
                parse("a", &format!("---\nmax_rounds: {bad}\n---\nrole"), &p()).is_err(),
                "{bad}"
            );
        }
        let t = parse("scout", &template("scout"), &p()).unwrap();
        assert_eq!(t.name, "scout");
        assert_eq!(t.toolsets.as_ref().map(Vec::len), Some(2));
    }

    #[test]
    fn a_profile_agent_replaces_the_global_one_of_the_same_name() {
        let home = std::env::temp_dir().join(format!("neo-agents-scope-{}", std::process::id()));
        let g = home.join(DIR);
        let own = home.join("profiles").join("work").join(DIR);
        std::fs::create_dir_all(&g).unwrap();
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(g.join("a.md"), "global A").unwrap();
        std::fs::write(g.join("b.md"), "global B").unwrap();
        std::fs::write(own.join("a.md"), "profile A").unwrap();
        let l = load_scoped(&home, "work");
        let a = l.agents.iter().find(|a| a.name == "a").unwrap();
        assert_eq!(a.prompt, "profile A");
        assert_eq!(l.agents.len(), 2);
        assert_eq!(
            load_scoped(&home, "default")
                .agents
                .iter()
                .find(|a| a.name == "a")
                .unwrap()
                .prompt,
            "global A"
        );
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn create_never_overwrites() {
        let home = std::env::temp_dir().join(format!("neo-agents-new-{}", std::process::id()));
        let p = create(&home, "scout").unwrap();
        assert!(p.exists());
        assert!(create(&home, "scout")
            .unwrap_err()
            .contains("already exists"));
        assert!(create(&home, "Bad Name").is_err());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn narrowing_never_widens() {
        let a = vec!["file".to_owned(), "web".to_owned()];
        let t = vec!["web".to_owned(), "terminal".to_owned()];
        assert_eq!(narrow(Some(&a), Some(&t)), Some(vec!["web".to_owned()]));
        assert_eq!(narrow(None, Some(&t)), Some(t.clone()));
        assert_eq!(narrow(None, None), None);
    }

    #[test]
    fn load_reads_a_folder_and_reports_problems() {
        let home = std::env::temp_dir().join(format!("neo-agents-{}", std::process::id()));
        let dir = home.join(DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b.md"), "Role B").unwrap();
        std::fs::write(dir.join("a.md"), "---\ndescription: A\n---\nRole A").unwrap();
        std::fs::write(dir.join("broken.md"), "---\ntools: [nope]\n---\nx").unwrap();
        std::fs::write(dir.join("notes.txt"), "ignored").unwrap();
        let l = load(&home);
        assert_eq!(
            l.agents.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(l.problems.len(), 1);
        assert!(l.problems[0].starts_with("broken.md"));
        std::fs::remove_dir_all(&home).unwrap();
    }
}
