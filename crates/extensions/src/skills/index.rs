//! Bloc `## Skills` du prompt système (texte d'upstream, `agent/prompt_builder.py`).

use std::collections::BTreeMap;

use super::catalog::one_line;
use super::{SkillMeta, INDEX_DESCRIPTION_MAX_CHARS};

/// Texte inséré dans l'index : une ligne, sans `<` ni `>` (aucune balise ne peut fermer le bloc).
fn neutral(s: &str) -> String {
    one_line(s).replace('<', "‹").replace('>', "›")
}

const GENERAL: &str = "general";

fn by_category<'a>(skills: &[&'a SkillMeta]) -> BTreeMap<&'a str, Vec<&'a SkillMeta>> {
    let mut m: BTreeMap<&str, Vec<&SkillMeta>> = BTreeMap::new();
    for s in skills {
        m.entry(s.category.as_deref().unwrap_or(GENERAL))
            .or_default()
            .push(s);
    }
    for v in m.values_mut() {
        v.sort_by(|a, b| a.name.cmp(&b.name));
    }
    m
}

/// Lignes de l'index : détaillées, ou « noms seulement » par catégorie.
fn lines(
    groups: &BTreeMap<&str, Vec<&SkillMeta>>,
    names_only: bool,
    desc_limit: usize,
) -> Vec<String> {
    let mut out = Vec::new();
    for (cat, entries) in groups {
        if entries.is_empty() {
            continue;
        }
        if names_only {
            let names: Vec<String> = entries.iter().map(|s| neutral(&s.name)).collect();
            out.push(format!(
                "  {} [names only]: {}",
                neutral(cat),
                names.join(", ")
            ));
            continue;
        }
        let indent = if entries.len() == 1 { "  " } else { "    " };
        if entries.len() > 1 {
            out.push(format!("  {}:", neutral(cat)));
        }
        for s in entries {
            let desc: String = neutral(&s.description).chars().take(desc_limit).collect();
            let name = neutral(&s.name);
            out.push(if desc.is_empty() {
                format!("{indent}- {name}")
            } else {
                format!("{indent}- {name}: {desc}")
            });
        }
    }
    out
}

fn joined(lines: &[String]) -> usize {
    lines.iter().map(|l| l.len() + 1).sum()
}

/// Rend l'index des skills. `max_bytes` borne **seulement** les lignes de
/// `<available_skills>` (note de coupe comprise) ; le texte fixe (≈ 1,2 Kio) et la note
/// « noms seulement » (≈ 0,2 Kio) s'y ajoutent : aux défauts (8192) l'index réel fait
/// ≈ 9,5 Kio. Chaque texte inséré est mis sur une ligne et sans `<`/`>`. Au-delà de la borne : au-delà, les catégories passent en « noms seulement », puis la liste est
/// coupée avec la note `(index truncated: <n> more skills, use skills_list)`.
/// Renvoie `""` s'il n'y a aucun skill.
pub fn render_index(skills: &[&SkillMeta], max_bytes: usize, web_available: bool) -> String {
    render_index_with(
        skills,
        max_bytes,
        web_available,
        INDEX_DESCRIPTION_MAX_CHARS,
    )
}

/// `render_index` with the longest description shown per skill (`skills.index_desc_limit`).
pub fn render_index_with(
    skills: &[&SkillMeta],
    max_bytes: usize,
    web_available: bool,
    desc_limit: usize,
) -> String {
    if skills.is_empty() {
        return String::new();
    }
    let groups = by_category(skills);
    let mut index_lines = lines(&groups, false, desc_limit);
    let mut names_only = false;
    if joined(&index_lines) > max_bytes {
        names_only = true;
        index_lines = lines(&groups, true, desc_limit);
    }
    if joined(&index_lines) > max_bytes {
        // Garde les premiers skills (ordre catégorie, nom) tant que cela tient avec la note.
        let flat: Vec<(&str, &SkillMeta)> = groups
            .iter()
            .flat_map(|(c, v)| v.iter().map(move |s| (*c, *s)))
            .collect();
        let total = flat.len();
        let mut best: Vec<String> = Vec::new();
        for keep in (0..total).rev() {
            let mut g: BTreeMap<&str, Vec<&SkillMeta>> = BTreeMap::new();
            for (c, s) in flat.iter().take(keep) {
                g.entry(*c).or_default().push(*s);
            }
            let mut l = lines(&g, true, desc_limit);
            l.push(format!(
                "(index truncated: {} more skills, use skills_list)",
                total - keep
            ));
            if joined(&l) <= max_bytes || keep == 0 {
                best = l;
                break;
            }
        }
        index_lines = best;
    }
    let hidden_note = if names_only {
        "\n(Categories marked [names only] have their descriptions omitted to save space — the skills work normally and load with skill_view(name) as usual.)"
    } else {
        ""
    };
    let basic_tools = if web_available {
        "web_search or terminal"
    } else {
        "terminal"
    };
    format!(
        "## Skills\n\
Before replying, scan the skills below. If a skill matches or is even partially relevant to your \
task, you MUST load it with skill_view(name) and follow its instructions. Err on the side of \
loading — it is always better to have context you don't need than to miss critical steps, pitfalls, \
or established workflows. Skills contain specialized knowledge — API endpoints, tool-specific \
commands, and proven workflows that outperform general-purpose approaches. Load the skill \
even if you think you could handle the task with basic tools like {basic_tools}. \
Skills also encode the user's preferred approach, conventions, and quality standards for tasks like \
code review, planning, and testing — load them even for tasks you already know how to do, because \
the skill defines how it should be done here.\n\
After difficult/iterative tasks, offer to save as a skill. If a skill you loaded was missing steps, \
had wrong commands, or needed pitfalls you discovered, update it before finishing.\n\
\n\
<available_skills>\n{}\n\
</available_skills>\n\n\
Only proceed without loading a skill if genuinely none are relevant to the task.{hidden_note}",
        index_lines.join("\n")
    )
}
