mod support;
use neo_core::{Tool, ToolCtx};
use neo_extensions::skills::{
    SkillCatalog, SkillSource, SkillViewTool, SkillsListTool, SKILL_VIEW_MAX_OUTPUT,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use support::{skill, write};
use tokio_util::sync::CancellationToken;

struct Src {
    catalog: Arc<SkillCatalog>,
    disabled: HashSet<String>,
}
#[async_trait::async_trait]
impl SkillSource for Src {
    async fn profile_of(&self, _session_id: &str) -> String {
        "default".into()
    }
    fn enabled_catalog(&self, _profile: &str) -> Arc<SkillCatalog> {
        self.catalog.clone()
    }
    fn is_enabled(&self, _profile: &str, name: &str) -> bool {
        !self.disabled.contains(name)
    }
}

fn ctx() -> ToolCtx {
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    ToolCtx {
        session_id: "s".into(),
        call_id: "c".into(),
        cancel: CancellationToken::new(),
        progress: tx,
        host: None,
    }
}

fn setup(root: &std::path::Path, disabled: &[&str]) -> Arc<Src> {
    let full = SkillCatalog::scan(root);
    // Catalogue « activé » : sans les désactivés.
    let enabled = full.filter_enabled(|n| !disabled.contains(&n));
    Arc::new(Src {
        catalog: Arc::new(enabled),
        disabled: disabled.iter().map(|s| s.to_string()).collect(),
    })
}

async fn run(t: &dyn Tool, args: Value) -> Value {
    let out = t.call(ctx(), args).await.unwrap();
    serde_json::from_str(&out.content).unwrap()
}

fn fixture() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    skill(t.path(), "demo", "demo", "Démo");
    write(t.path(), "demo/references/api.md", "# API\n");
    write(t.path(), "demo/scripts/run.sh", "echo hi\n");
    skill(t.path(), "dev/other", "other", "Autre");
    write(t.path(), ".env", "SECRET=1\n");
    t
}

#[tokio::test]
async fn metadata_of_tools() {
    let t = fixture();
    let src = setup(t.path(), &[]);
    let l = SkillsListTool::new(src.clone());
    let v = SkillViewTool::new(src);
    assert_eq!(l.name(), "skills_list");
    assert_eq!(v.name(), "skill_view");
    assert!(l.approval(&json!({})).is_none() && v.approval(&json!({})).is_none());
    assert_eq!(v.max_output_bytes(), SKILL_VIEW_MAX_OUTPUT);
    assert_eq!(v.schema()["parameters"]["required"], json!(["name"]));
    assert_eq!(l.schema()["parameters"]["required"], json!([]));
}

#[tokio::test]
async fn list_all_and_by_category() {
    let t = fixture();
    let l = SkillsListTool::new(setup(t.path(), &[]));
    let r = run(&l, json!({})).await;
    assert_eq!(r["success"], true);
    assert_eq!(r["count"], 2);
    assert_eq!(r["categories"], json!(["dev"]));
    assert_eq!(
        r["skills"][0],
        json!({"name":"demo","description":"Démo","category":null})
    );
    assert_eq!(
        r["hint"],
        "Use skill_view(name) to see full content, tags, and linked files"
    );
    let r = run(&l, json!({"category":"dev"})).await;
    assert_eq!(r["count"], 1);
    assert_eq!(r["skills"][0]["name"], "other");
}

#[tokio::test]
async fn view_content_and_linked_files() {
    let t = fixture();
    let v = SkillViewTool::new(setup(t.path(), &[]));
    let r = run(&v, json!({"name":"demo"})).await;
    assert_eq!(r["success"], true);
    assert_eq!(r["name"], "demo");
    assert_eq!(r["path"], "skills/demo/SKILL.md");
    assert!(r["content"].as_str().unwrap().contains("Corps de demo."));
    assert_eq!(
        r["linked_files"]["references"],
        json!(["references/api.md"])
    );
    assert_eq!(r["linked_files"]["scripts"], json!(["scripts/run.sh"]));
    assert!(r.get("skill_dir").is_none());
    assert!(!r.to_string().contains(t.path().to_str().unwrap()));
    let r = run(&v, json!({"name":"other"})).await;
    assert!(r["linked_files"].is_null());
}

#[tokio::test]
async fn view_linked_file() {
    let t = fixture();
    let v = SkillViewTool::new(setup(t.path(), &[]));
    let r = run(&v, json!({"name":"demo","file_path":"references/api.md"})).await;
    assert_eq!(r["success"], true);
    assert_eq!(r["content"], "# API\n");
    assert_eq!(r["file"], "references/api.md");
}

const REL: &str = "file_path must be relative to the skill directory";

#[tokio::test]
async fn view_refuses_traversal_absolute_hostile() {
    let t = fixture();
    let v = SkillViewTool::new(setup(t.path(), &[]));
    for p in [
        "../../.env",
        "../.env",
        "references/../../../.env",
        "/etc/passwd",
        "",
        "a\0b",
        "..\\x",
        "C:\\x",
    ] {
        let r = run(&v, json!({"name":"demo","file_path":p})).await;
        assert_eq!(r, json!({"success":false,"error":REL}), "file_path {p:?}");
    }
    for n in ["../demo", "demo/../..", "/etc/passwd", "..", "", "a/b"] {
        let r = run(&v, json!({"name":n})).await;
        assert_eq!(r["success"], false, "{n:?}");
        assert_eq!(r["error"], format!("Skill '{n}' not found."));
    }
    let r = run(&v, json!({"name":"demo","file_path":"nope.md"})).await;
    assert_eq!(
        r,
        json!({"success":false,"error":"File not found: nope.md"})
    );
    // Un dossier n'est pas un fichier régulier.
    let r = run(&v, json!({"name":"demo","file_path":"references"})).await;
    assert_eq!(
        r,
        json!({"success":false,"error":"File not found: references"})
    );
}

#[cfg(unix)]
#[tokio::test]
async fn view_refuses_symlinks() {
    use std::os::unix::fs::symlink;
    let t = fixture();
    symlink("/etc/passwd", t.path().join("demo/references/pw.md")).unwrap();
    symlink(t.path(), t.path().join("demo/assets")).unwrap();
    let v = SkillViewTool::new(setup(t.path(), &[]));
    let r = run(&v, json!({"name":"demo","file_path":"references/pw.md"})).await;
    assert_eq!(r, json!({"success":false,"error":REL}));
    let r = run(&v, json!({"name":"demo","file_path":"assets/.env"})).await;
    assert_eq!(r, json!({"success":false,"error":REL}));
    // Et le lien n'est pas listé.
    let r = run(&v, json!({"name":"demo"})).await;
    assert_eq!(
        r["linked_files"]["references"],
        json!(["references/api.md"])
    );
    assert!(r["linked_files"].get("assets").is_none());
}

#[tokio::test]
async fn view_file_too_large_and_binary() {
    let t = fixture();
    write(t.path(), "demo/references/big.txt", &"a".repeat(262_145));
    std::fs::write(t.path().join("demo/references/bin.dat"), [0xff, 0xfe]).unwrap();
    let v = SkillViewTool::new(setup(t.path(), &[]));
    let r = run(&v, json!({"name":"demo","file_path":"references/big.txt"})).await;
    assert_eq!(
        r,
        json!({"success":false,"error":"File too large: references/big.txt"})
    );
    let r = run(&v, json!({"name":"demo","file_path":"references/bin.dat"})).await;
    assert_eq!(r["success"], false);
}

#[tokio::test]
async fn view_disabled_and_unknown() {
    let t = fixture();
    let v = SkillViewTool::new(setup(t.path(), &["demo"]));
    let r = run(&v, json!({"name":"demo"})).await;
    assert_eq!(
        r,
        json!({"success":false,"error":"Skill 'demo' is disabled. Enable it with `neo skills` or inspect the files directly on disk."})
    );
    let r = run(&v, json!({"name":"demo","file_path":"references/api.md"})).await;
    assert_eq!(r["success"], false);
    let r = run(&v, json!({"name":"ghost"})).await;
    assert_eq!(
        r,
        json!({"success":false,"error":"Skill 'ghost' not found."})
    );
    // skills_list ne montre pas le désactivé.
    let l = SkillsListTool::new(setup(t.path(), &["demo"]));
    assert_eq!(run(&l, json!({})).await["count"], 1);
}

#[tokio::test]
async fn view_reads_live_content() {
    let t = fixture();
    let v = SkillViewTool::new(setup(t.path(), &[]));
    write(
        t.path(),
        "demo/SKILL.md",
        "---\nname: demo\ndescription: Démo\n---\nNOUVEAU\n",
    );
    let r = run(&v, json!({"name":"demo"})).await;
    assert!(r["content"].as_str().unwrap().contains("NOUVEAU"));
}
