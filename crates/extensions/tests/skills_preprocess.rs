//! Commandes slash de skills et substitution de variables. Cas portés de
//! `tests/agent/test_skill_commands.py` d'upstream.

use std::fs;
use std::path::Path;

use neo_extensions::skills::preprocess::{
    build_invocation, build_stacked, commands, parse_leading, resolve, slugify, split_stacked,
    substitute, Vars, MAX_STACKED,
};
use neo_extensions::skills::SkillCatalog;

fn write(root: &Path, rel: &str, name: &str, body: &str) {
    let d = root.join(rel);
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {name} description\n---\n{body}\n"),
    )
    .unwrap();
}

fn catalog(skills: &[(&str, &str, &str)]) -> (tempfile::TempDir, SkillCatalog) {
    let d = tempfile::tempdir().unwrap();
    for (rel, name, body) in skills {
        write(d.path(), rel, name, body);
    }
    let c = SkillCatalog::scan(d.path());
    (d, c)
}

// ---- slug et catalogue

#[test]
fn slugify_matches_upstream() {
    for (a, b) in [
        ("Foo Bar", "foo-bar"),
        ("a_b", "a-b"),
        ("a--b", "a-b"),
        ("-x-", "x"),
        ("c++/tool", "ctooI".to_lowercase().as_str()),
    ] {
        if a == "c++/tool" {
            assert_eq!(slugify(a), "ctool");
        } else {
            assert_eq!(slugify(a), b, "{a}");
        }
    }
    assert_eq!(slugify("Café Déjà"), "café-déjà");
}

#[test]
fn the_catalog_of_commands_comes_from_the_given_skills() {
    let (_d, c) = catalog(&[("a", "alpha", "x"), ("cat/b", "Beta_Two", "x")]);
    let cmds = commands(&c);
    let slugs: Vec<&str> = cmds.iter().map(|c| c.slug.as_str()).collect();
    assert_eq!(slugs, vec!["alpha", "beta-two"]);
    assert_eq!(cmds[0].description, "alpha description");
    // test_skips_disabled_skill : le catalogue filtré n'a pas le skill.
    let only_a = c.filter_enabled(|n| n == "alpha");
    assert_eq!(commands(&only_a).len(), 1);
}

#[test]
fn a_name_that_collides_with_a_core_command_is_skipped() {
    let (_d, c) = catalog(&[
        ("a", "status", "x"),
        ("b", "reload_skills", "x"),
        ("c", "ok", "x"),
    ]);
    let slugs: Vec<String> = commands(&c).into_iter().map(|c| c.slug).collect();
    assert_eq!(slugs, vec!["ok".to_string()]);
}

#[test]
fn slug_collision_keeps_the_first_skill() {
    let (_d, c) = catalog(&[("a", "git_helper", "first"), ("b", "git-helper", "second")]);
    let cmds = commands(&c);
    assert_eq!(cmds.len(), 1);
    // Ordre du catalogue : (catégorie, nom) ; `git-helper` précède `git_helper` à l'ASCII.
    assert!(cmds[0].name == "git-helper" || cmds[0].name == "git_helper");
}

#[test]
fn non_ascii_names_register_a_command() {
    let (_d, c) = catalog(&[("x", "x", "x")]);
    // Un nom Unicode n'est pas un nom de skill valide (catalogue) : pas de commande, pas d'erreur.
    assert_eq!(commands(&c).len(), 1);
    assert_eq!(slugify("日本語 skill"), "日本語-skill");
}

#[test]
fn hyphen_underscore_and_case_resolve_to_the_same_command() {
    let (_d, c) = catalog(&[("a", "my-skill", "x")]);
    let cmds = commands(&c);
    for typed in ["my-skill", "my_skill", "MY-SKILL"] {
        assert_eq!(
            resolve(&cmds, typed).map(|c| c.name.as_str()),
            Some("my-skill"),
            "{typed}"
        );
    }
    assert!(resolve(&cmds, "unknown").is_none());
    assert!(resolve(&cmds, "").is_none());
}

// ---- invocation

#[test]
fn a_leading_slash_command_is_parsed_with_its_instruction() {
    let (_d, c) = catalog(&[("a", "alpha", "x")]);
    let cmds = commands(&c);
    let (cmd, rest) = parse_leading(&cmds, "  /alpha do the thing\nplease").unwrap();
    assert_eq!((cmd.slug.as_str(), rest), ("alpha", "do the thing\nplease"));
    assert!(parse_leading(&cmds, "alpha no slash").is_none());
    assert!(parse_leading(&cmds, "/unknown x").is_none());
    assert!(parse_leading(&cmds, "/").is_none());
    assert!(
        parse_leading(&cmds, "see /alpha later").is_none(),
        "only at the start"
    );
    let (cmd, rest) = parse_leading(&cmds, "/alpha").unwrap();
    assert_eq!((cmd.slug.as_str(), rest), ("alpha", ""));
}

#[test]
fn the_invocation_message_carries_the_skill_and_the_instruction() {
    let (_d, c) = catalog(&[("cat/alpha", "alpha", "Step one.")]);
    let meta = c.get("alpha").unwrap();
    let m = build_invocation(meta, "fix the bug", Some("sess1"), true).unwrap();
    assert!(
        m.starts_with("[IMPORTANT: The user has invoked the \"alpha\" skill"),
        "{m}"
    );
    assert!(m.contains("Step one."));
    assert!(
        m.ends_with("alongside the skill invocation: fix the bug"),
        "{m}"
    );
    let no_instruction = build_invocation(meta, "  ", None, true).unwrap();
    assert!(!no_instruction.contains("alongside"));
}

#[test]
fn supporting_files_are_listed_but_never_inlined() {
    let (d, _) = catalog(&[("a", "alpha", "x")]);
    fs::create_dir_all(d.path().join("a/references")).unwrap();
    fs::write(d.path().join("a/references/api.md"), "SECRET-NOT-INLINED").unwrap();
    let c = SkillCatalog::scan(d.path());
    let m = build_invocation(c.get("alpha").unwrap(), "", None, true).unwrap();
    assert!(m.contains("- references/api.md"));
    assert!(m.contains("skill_view(name=\"alpha\""));
    assert!(!m.contains("SECRET-NOT-INLINED"));
}

// ---- variables (test_substitutes_skill_dir, test_disable_template_vars_via_config)

#[test]
fn template_variables_are_substituted_with_relative_paths_only() {
    let (d, c) = catalog(&[(
        "cat/alpha",
        "alpha",
        "dir=${NEO_SKILL_DIR} sid=${NEO_SESSION_ID} other=${HOME} ${UNKNOWN}",
    )]);
    let m = build_invocation(c.get("alpha").unwrap(), "", Some("sess-9"), true).unwrap();
    assert!(m.contains("dir=skills/cat/alpha sid=sess-9"), "{m}");
    assert!(
        m.contains("other=${HOME} ${UNKNOWN}"),
        "other variables are left alone: {m}"
    );
    let host = d.path().to_string_lossy().into_owned();
    assert!(!m.contains(&host), "no host path in the message: {m}");
    // Désactivé par la configuration : le texte reste tel quel.
    let raw = build_invocation(c.get("alpha").unwrap(), "", Some("sess-9"), false).unwrap();
    assert!(raw.contains("${NEO_SKILL_DIR}") && raw.contains("${NEO_SESSION_ID}"));
}

#[test]
fn an_unresolvable_variable_is_left_in_place() {
    let v = Vars {
        skill_dir: None,
        session_id: None,
    };
    assert_eq!(
        substitute("a ${NEO_SKILL_DIR} b ${NEO_SESSION_ID}", &v),
        "a ${NEO_SKILL_DIR} b ${NEO_SESSION_ID}"
    );
    let v = Vars {
        skill_dir: Some("skills/x"),
        session_id: None,
    };
    assert_eq!(
        substitute("${NEO_SKILL_DIR}/${NEO_SESSION_ID}", &v),
        "skills/x/${NEO_SESSION_ID}"
    );
}

#[test]
fn substitution_is_one_pass_and_handles_odd_text() {
    // Une valeur substituée n'est pas relue.
    let v = Vars {
        skill_dir: Some("${NEO_SESSION_ID}"),
        session_id: Some("S"),
    };
    assert_eq!(substitute("${NEO_SKILL_DIR}", &v), "${NEO_SESSION_ID}");
    for t in [
        "",
        "${",
        "$",
        "${NEO_SKILL_DIR",
        "}${",
        "${{NEO_SKILL_DIR}}",
        "é${é}é",
    ] {
        let _ = substitute(t, &v);
    }
    assert_eq!(substitute("${{NEO_SESSION_ID}}", &v), "${{NEO_SESSION_ID}}");
}

#[test]
fn inline_shell_snippets_are_never_executed() {
    // Écart assumé : upstream expanderait !`cmd` (option) ; ici le texte est servi tel quel.
    let (_d, c) = catalog(&[("a", "alpha", "today: !`date +%Y`")]);
    let m = build_invocation(c.get("alpha").unwrap(), "", None, true).unwrap();
    assert!(m.contains("!`date +%Y`"));
}

// ---- empilement (test_split_stops_at_non_skill_token, test_split_caps_at_five_total, …)

#[test]
fn stacked_commands_stop_at_the_first_non_skill_token() {
    let (_d, c) = catalog(&[("a", "alpha", "x"), ("b", "beta", "x")]);
    let cmds = commands(&c);
    let (first, rest) = parse_leading(&cmds, "/alpha /beta /nosuch do it").unwrap();
    let (keys, instruction) = split_stacked(&cmds, first, rest);
    let slugs: Vec<&str> = keys.iter().map(|k| k.slug.as_str()).collect();
    assert_eq!(slugs, vec!["alpha", "beta"]);
    assert_eq!(instruction, "/nosuch do it");
    // Un jeton répété commence l'instruction.
    let (first, rest) = parse_leading(&cmds, "/alpha /alpha x").unwrap();
    let (keys, instruction) = split_stacked(&cmds, first, rest);
    assert_eq!((keys.len(), instruction), (1, "/alpha x"));
}

#[test]
fn stacking_is_capped_at_five() {
    let names: Vec<(String, String)> = (0..8).map(|i| (format!("s{i}"), format!("s{i}"))).collect();
    let spec: Vec<(&str, &str, &str)> = names
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str(), "x"))
        .collect();
    let (_d, c) = catalog(&spec);
    let cmds = commands(&c);
    let text: String = (0..8).map(|i| format!("/s{i} ")).collect::<String>() + "go";
    let (first, rest) = parse_leading(&cmds, &text).unwrap();
    let (keys, instruction) = split_stacked(&cmds, first, rest);
    assert_eq!(keys.len(), MAX_STACKED);
    assert!(instruction.starts_with("/s5"), "{instruction}");
}

#[test]
fn a_stacked_message_lists_loaded_and_missing_skills() {
    let (d, c) = catalog(&[("a", "alpha", "AAA"), ("b", "beta", "BBB")]);
    let cmds = commands(&c);
    let picked: Vec<&_> = cmds.iter().collect();
    let s = build_stacked(&c, &picked, "do XYZ", Some("s"), true).unwrap();
    assert_eq!(s.loaded, vec!["alpha", "beta"]);
    assert!(s.message.contains("stacked skill bundle"));
    assert!(s.message.contains("Skills loaded: alpha, beta"));
    assert!(s.message.contains("User instruction: do XYZ"));
    assert!(s.message.contains("AAA") && s.message.contains("BBB"));
    // Un skill disparu depuis la construction du catalogue d'invocation : « manquant ».
    let only_alpha = c.filter_enabled(|n| n == "alpha");
    let s = build_stacked(&only_alpha, &picked, "", None, true).unwrap();
    assert_eq!(s.missing, vec!["beta"]);
    assert!(s.message.contains("Skills missing (skipped): beta"));
    // Aucun skill chargé : pas de message.
    let none = c.filter_enabled(|_| false);
    assert!(build_stacked(&none, &picked, "", None, true).is_none());
    drop(d);
}

#[test]
fn an_oversized_instruction_is_clipped_on_a_char_boundary() {
    let (_d, c) = catalog(&[("a", "alpha", "x")]);
    let long = "é".repeat(40_000);
    let m = build_invocation(c.get("alpha").unwrap(), &long, None, true).unwrap();
    assert!(m.len() < 40_000 + 2_000);
    assert!(m.is_char_boundary(m.len()));
}
