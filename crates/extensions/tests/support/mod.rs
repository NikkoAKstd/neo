#![allow(dead_code)]
use std::path::Path;

/// Écrit `root/<rel>` (dossiers créés) avec ce contenu.
pub fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

pub fn skill(root: &Path, rel_dir: &str, name: &str, desc: &str) {
    write(
        root,
        &format!("{rel_dir}/SKILL.md"),
        &format!("---\nname: {name}\ndescription: {desc}\n---\n# {name}\n\nCorps de {name}.\n"),
    );
}
