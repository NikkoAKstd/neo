//! `neo plugins` : sorties, codes de sortie et écritures de `config.yaml`, sur un dossier de données
//! temporaire et un terminal scripté. Aucun code de plugin n'est exécuté.
#![cfg(unix)]

use std::collections::VecDeque;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use clap::Parser;
use neo_cli::args::{Cli, Command, PluginsAction};
use neo_cli::plugins::{run_in, Ctx};
use neo_cli::render::sink;
use neo_cli::term::{Input, Terminal};
use serde_json::{json, Value};

struct Term {
    interactive: bool,
    inputs: Mutex<VecDeque<Input>>,
    said: Mutex<String>,
}

impl Term {
    fn new(interactive: bool, lines: &[&str]) -> Arc<Term> {
        Arc::new(Term {
            interactive,
            inputs: Mutex::new(lines.iter().map(|l| Input::Line((*l).into())).collect()),
            said: Mutex::default(),
        })
    }
}

#[async_trait]
impl Terminal for Term {
    fn interactive(&self) -> bool {
        self.interactive
    }
    async fn read_line(&self, _p: &str, _h: bool) -> Input {
        self.inputs
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Input::Eof)
    }
    fn say(&self, t: &str) {
        self.said.lock().unwrap().push_str(t);
    }
}

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);
impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Home {
    _t: tempfile::TempDir,
    ctx: Ctx,
}

fn home() -> Home {
    let t = tempfile::tempdir().unwrap();
    let base = t.path().canonicalize().unwrap();
    fs::create_dir_all(base.join("plugins")).unwrap();
    Home {
        ctx: Ctx::new(base.clone(), base, None),
        _t: t,
    }
}

fn plugin(h: &Home, name: &str, manifest: &str) {
    let d = h.ctx.home.join("plugins").join(name);
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("plugin.yaml"), manifest).unwrap();
    fs::write(d.join("__init__.py"), "").unwrap();
}

fn action(args: &[&str]) -> Option<PluginsAction> {
    let mut v = vec!["neo", "plugins"];
    v.extend_from_slice(args);
    match Cli::try_parse_from(v).unwrap().command {
        Some(Command::Plugins { action }) => action,
        _ => panic!("pas une commande plugins"),
    }
}

async fn run(h: &Home, args: &[&str]) -> (neo_cli::Result<u8>, String) {
    run_term(h, args, Term::new(false, &[])).await
}

async fn run_term(h: &Home, args: &[&str], term: Arc<Term>) -> (neo_cli::Result<u8>, String) {
    let buf = Buf::default();
    let r = run_in(&h.ctx, action(args), term, sink(buf.clone())).await;
    let out = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    (r, out)
}

fn config(h: &Home) -> Value {
    let t = fs::read_to_string(h.ctx.home.join("config.yaml")).unwrap_or_default();
    serde_saphyr::from_str(&t).unwrap_or(Value::Null)
}

const OK: &str = "name: acme\nversion: '1.0'\ndescription: Does things\n";

#[tokio::test]
async fn list_json_plain_and_table_agree_with_the_state() {
    let h = home();
    plugin(&h, "acme", OK);
    plugin(
        &h,
        "other",
        "name: other\nversion: '2.0'\ndescription: Other\n",
    );
    run(&h, &["enable", "acme"]).await.0.unwrap();
    let (r, out) = run(&h, &["list", "--json"]).await;
    assert_eq!(r.unwrap(), 0);
    let j: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        j[0],
        json!({"name": "acme", "status": "enabled", "version": "1.0", "description": "Does things", "source": "user", "removed": null})
    );
    assert_eq!(j[1]["status"], "not enabled");
    let (_, out) = run(&h, &["list", "--plain"]).await;
    assert_eq!(
        out,
        "enabled      user     1.0      acme\nnot enabled  user     2.0      other\n"
    );
    let (_, out) = run(&h, &["ls", "--enabled", "--user"]).await;
    assert!(
        out.contains("acme")
            && !out.contains("other")
            && out.contains("Plugins are opt-in by default"),
        "{out}"
    );
    let (_, out) = run(&h, &["list", "--enabled", "--plain"]).await;
    assert_eq!(out.lines().count(), 1);
}

#[tokio::test]
async fn an_empty_home_says_so_and_a_filter_with_no_match_too() {
    let h = home();
    let (r, out) = run(&h, &["list"]).await;
    assert_eq!(r.unwrap(), 0);
    assert!(out.starts_with("No plugins installed."), "{out}");
    plugin(&h, "acme", OK);
    let (_, out) = run(&h, &["list", "--enabled"]).await;
    assert_eq!(out, "No plugins matched the selected filters.\n");
}

#[tokio::test]
async fn enable_and_disable_write_the_canonical_key_and_report_no_ops() {
    let h = home();
    fs::create_dir_all(h.ctx.home.join("plugins/obs/trace")).unwrap();
    fs::write(
        h.ctx.home.join("plugins/obs/trace/plugin.yaml"),
        "name: trace-manifest\nversion: '1'\ndescription: d\n",
    )
    .unwrap();
    let (r, out) = run(&h, &["enable", "trace-manifest"]).await;
    assert_eq!(r.unwrap(), 0);
    assert!(
        out.contains("Plugin obs/trace enabled.") && out.contains("next session"),
        "{out}"
    );
    assert_eq!(config(&h)["plugins"]["enabled"], json!(["obs/trace"]));
    let (_, out) = run(&h, &["enable", "trace"]).await;
    assert_eq!(out, "Plugin 'obs/trace' is already enabled.\n");
    let (_, out) = run(&h, &["disable", "obs/trace"]).await;
    assert!(out.contains("Plugin obs/trace disabled."), "{out}");
    let c = config(&h);
    assert_eq!(
        (
            c["plugins"]["enabled"].clone(),
            c["plugins"]["disabled"].clone()
        ),
        (json!([]), json!(["obs/trace"]))
    );
    let (_, out) = run(&h, &["disable", "trace"]).await;
    assert_eq!(out, "Plugin 'obs/trace' is already disabled.\n");
}

#[tokio::test]
async fn an_unknown_name_fails_without_touching_the_config() {
    let h = home();
    plugin(&h, "acme", OK);
    let (r, _) = run(&h, &["enable", "ghost"]).await;
    assert!(r.unwrap_err().0.starts_with("No plugin named 'ghost'."));
    assert!(!h.ctx.home.join("config.yaml").exists());
    let (r, _) = run(&h, &["show", "ghost"]).await;
    assert!(r.unwrap_err().0.contains("Plugin 'ghost' not found."));
    let (r, _) = run(&h, &["capabilities", "ghost"]).await;
    assert!(r.is_err());
}

#[tokio::test]
async fn enabling_a_plugin_that_declares_capabilities_grants_nothing_and_says_so() {
    let h = home();
    plugin(
        &h,
        "capplug",
        "name: capplug\nversion: '1'\ndescription: d\ncapabilities: [tools.override]\n",
    );
    let (_, out) = run(&h, &["enable", "capplug"]).await;
    assert!(
        out.contains("Capabilities declared but NOT granted: tools.override"),
        "{out}"
    );
    assert!(config(&h)["plugins"].get("entries").is_none());
    let (_, out) = run(&h, &["capabilities"]).await;
    assert!(
        out.contains("capplug (user)\n  tools.override: not granted\n"),
        "{out}"
    );
    let (_, out) = run(&h, &["capabilities", "capplug"]).await;
    assert!(out.starts_with("capplug (user)"));
}

#[tokio::test]
async fn show_prints_details_and_info_is_an_alias() {
    let h = home();
    plugin(&h, "acme", OK);
    let (r, out) = run(&h, &["show", "acme"]).await;
    assert_eq!(r.unwrap(), 0);
    assert!(
        out.starts_with("acme v1.0\nDoes things\nStatus: not enabled\n"),
        "{out}"
    );
    assert_eq!(run(&h, &["info", "acme"]).await.1, out);
}

#[tokio::test]
async fn validate_exits_1_on_failure_and_supports_json() {
    let h = home();
    let good = h.ctx.home.join("good");
    fs::create_dir_all(&good).unwrap();
    fs::write(good.join("plugin.yaml"), OK).unwrap();
    fs::write(good.join("__init__.py"), "").unwrap();
    let (r, out) = run(&h, &["validate", good.to_str().unwrap()]).await;
    assert_eq!(r.unwrap(), 0);
    assert!(
        out.contains("✓ manifest — plugin.yaml parses") && out.ends_with("Validation passed.\n"),
        "{out}"
    );
    let bad = h.ctx.home.join("bad");
    fs::create_dir_all(&bad).unwrap();
    fs::write(bad.join("plugin.yaml"), "name: bad\n").unwrap();
    let (r, out) = run(&h, &["validate", bad.to_str().unwrap(), "--json"]).await;
    assert_eq!(r.unwrap(), 1);
    let j: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(j["ok"], false);
    assert!(
        out.starts_with("{\n  \"ok\": false,\n  \"checks\": ["),
        "{out}"
    );
    let (r, out) = run(&h, &["validate", "nope"]).await;
    assert_eq!(r.unwrap(), 1);
    assert!(out.contains("✗ plugin directory"), "{out}");
}

#[tokio::test]
async fn doctor_reports_and_only_fails_with_ci() {
    let h = home();
    plugin(
        &h,
        "acme",
        "name: acme\nversion: '1'\ndescription: d\nprovides_tools: nope\n",
    );
    let (r, out) = run(&h, &["doctor", "acme"]).await;
    assert_eq!(r.unwrap(), 0);
    assert!(
        out.contains("ERROR: provides_tools must be a list"),
        "{out}"
    );
    assert_eq!(run(&h, &["doctor", "acme", "--ci"]).await.0.unwrap(), 1);
    plugin(&h, "fine", OK);
    let (r, out) = run(&h, &["doctor", "fine", "--ci"]).await;
    assert_eq!(r.unwrap(), 0);
    assert!(out.contains("OK: manifest parsing"), "{out}");
}

#[tokio::test]
async fn the_picker_needs_a_terminal() {
    let h = home();
    plugin(&h, "acme", OK);
    let (r, out) = run(&h, &[]).await;
    assert_eq!(r.unwrap(), 0);
    assert!(
        out.starts_with("Interactive mode requires a terminal."),
        "{out}"
    );
    assert!(!h.ctx.home.join("config.yaml").exists());
}

#[tokio::test]
async fn the_picker_saves_only_the_toggled_rows() {
    let h = home();
    plugin(&h, "acme", OK);
    plugin(&h, "other", "name: other\nversion: '2'\ndescription: d\n");
    run(&h, &["enable", "other"]).await.0.unwrap();
    let term = Term::new(true, &["1", "2", "7", "x", ""]); // acme on, other off ; 7 et x ignorés
    let (r, out) = run_term(&h, &[], term.clone()).await;
    assert_eq!(r.unwrap(), 0);
    assert!(out.contains("1 turned on, 1 turned off."), "{out}");
    let c = config(&h);
    assert_eq!(
        (
            c["plugins"]["enabled"].clone(),
            c["plugins"]["disabled"].clone()
        ),
        (json!(["acme"]), json!(["other"]))
    );
    let said = term.said.lock().unwrap().clone();
    assert!(
        said.contains("[ ]  1. acme — Does things") && said.contains("[✓]  2. other"),
        "{said}"
    );
    // confirmer sans rien changer n'écrit rien
    let before = fs::read_to_string(h.ctx.home.join("config.yaml")).unwrap();
    let (_, out) = run_term(&h, &[], Term::new(true, &[""])).await;
    assert_eq!(out, "General plugins unchanged.\n");
    assert_eq!(
        fs::read_to_string(h.ctx.home.join("config.yaml")).unwrap(),
        before
    );
}

#[tokio::test]
async fn an_interrupted_picker_saves_nothing() {
    let h = home();
    plugin(&h, "acme", OK);
    let term = Arc::new(Term {
        interactive: true,
        inputs: Mutex::new(VecDeque::from([
            Input::Line("1".into()),
            Input::Interrupted,
        ])),
        said: Mutex::default(),
    });
    let (r, out) = run_term(&h, &[], term).await;
    assert_eq!(r.unwrap(), 0);
    assert_eq!(out, "Cancelled: nothing saved.\n");
    assert!(!h.ctx.home.join("config.yaml").exists());
}

#[tokio::test]
async fn a_malformed_install_record_stops_list_instead_of_hiding_pins() {
    let h = home();
    plugin(&h, "acme", OK);
    fs::write(h.ctx.home.join("plugins/.install-metadata.json"), "{bad").unwrap();
    let (r, _) = run(&h, &["list"]).await;
    assert!(r.unwrap_err().0.contains("install metadata"));
}

#[allow(dead_code)]
fn _unused(_: &Path) {}
