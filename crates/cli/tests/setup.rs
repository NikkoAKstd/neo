//! `neo setup` : l'assistant pas à pas, sur un terminal scripté.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use neo_cli::render::sink;
use neo_cli::setup;
use neo_cli::term::{Input, Terminal};
use neo_store::config::{read_env_secret, Config, CONFIG_FILE};

struct Script {
    interactive: bool,
    inputs: Mutex<VecDeque<Input>>,
}

impl Script {
    fn new(interactive: bool, lines: &[&str]) -> Arc<Script> {
        Arc::new(Script {
            interactive,
            inputs: Mutex::new(lines.iter().map(|l| Input::Line((*l).into())).collect()),
        })
    }
}

#[async_trait]
impl Terminal for Script {
    fn interactive(&self) -> bool {
        self.interactive
    }
    async fn read_line(&self, _prompt: &str, _history: bool) -> Input {
        self.inputs
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Input::Eof)
    }
    fn say(&self, _text: &str) {}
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

impl Buf {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

#[tokio::test]
async fn a_full_run_writes_config_and_key() {
    let home = tempfile::tempdir().unwrap();
    let err = Buf::default();
    // provider 3 (groq), clé, modèle par défaut (Entrée), confirmation (Entrée).
    let term = Script::new(true, &["3", "gsk-secret-1234", "", "", ""]);
    let code = setup::run(home.path(), term, sink(err.clone()))
        .await
        .unwrap();
    assert_eq!(code, 0, "{}", err.text());

    let c = Config::load(home.path()).unwrap();
    assert_eq!(c.default_model.as_deref(), Some("groq"));
    assert_eq!(c.providers["groq"].api_key_env, "GROQ_KEY");
    assert_eq!(c.models["groq"].model, "llama-3.3-70b-versatile");
    assert_eq!(
        read_env_secret(home.path(), "GROQ_KEY").as_deref(),
        Some("gsk-secret-1234")
    );
    let out = err.text();
    assert!(
        out.contains("Provider 1/5") && out.contains("Review 5/5"),
        "{out}"
    );
    assert!(!out.contains("gsk-secret-1234"), "the key must stay masked");
}

#[tokio::test]
async fn a_local_provider_asks_for_no_key() {
    let home = tempfile::tempdir().unwrap();
    let err = Buf::default();
    let term = Script::new(true, &["5", "", "llama3", "", "y"]);
    let code = setup::run(home.path(), term, sink(err.clone()))
        .await
        .unwrap();
    assert_eq!(code, 0, "{}", err.text());
    assert!(!home.path().join(".env").exists());
    let c = Config::load(home.path()).unwrap();
    assert_eq!(c.models["ollama"].model, "llama3");
}

#[tokio::test]
async fn cancelling_or_declining_writes_nothing() {
    let home = tempfile::tempdir().unwrap();
    // Ctrl-D à l'étape 2.
    let term = Script::new(true, &["1"]);
    let code = setup::run(home.path(), term, sink(Buf::default()))
        .await
        .unwrap();
    assert_eq!(code, 1);
    assert!(!home.path().join(CONFIG_FILE).exists());

    // « n » à la confirmation.
    let term = Script::new(true, &["5", "", "", "", "n"]);
    let code = setup::run(home.path(), term, sink(Buf::default()))
        .await
        .unwrap();
    assert_eq!(code, 1);
    assert!(!home.path().join(CONFIG_FILE).exists());
}

#[tokio::test]
async fn invalid_answers_are_asked_again_and_custom_works() {
    let home = tempfile::tempdir().unwrap();
    let err = Buf::default();
    // menu : « 9 » refusé, puis 6 (custom) ; nom invalide, bon nom ; URL invalide, bonne URL ;
    // variable de clé vide ; modèle ; confirmation.
    let term = Script::new(
        true,
        &[
            "9",
            "6",
            "Bad Name",
            "mine",
            "ftp://x",
            "http://127.0.0.1:8080/v1",
            "",
            "m1",
            "",
            "",
        ],
    );
    let code = setup::run(home.path(), term, sink(err.clone()))
        .await
        .unwrap();
    assert_eq!(code, 0, "{}", err.text());
    let c = Config::load(home.path()).unwrap();
    assert_eq!(c.providers["mine"].base_url, "http://127.0.0.1:8080/v1");
    assert_eq!(c.models["mine"].model, "m1");
}

#[tokio::test]
async fn setup_refuses_a_non_interactive_input() {
    let home = tempfile::tempdir().unwrap();
    let term = Script::new(false, &[]);
    let e = setup::run(home.path(), term, sink(Buf::default()))
        .await
        .unwrap_err();
    assert!(e.0.contains("needs a terminal"), "{e}");
}

#[tokio::test]
async fn the_options_step_sets_approvals_tools_and_skills() {
    let home = tempfile::tempdir().unwrap();
    let err = Buf::default();
    // groq, clé, modèle, options oui, menu 2 (smart), outils non, envs non, skills non, confirmation.
    let term = Script::new(true, &["3", "gsk-1234", "", "y", "2", "n", "n", "n", ""]);
    let code = setup::run(home.path(), term, sink(err.clone()))
        .await
        .unwrap();
    assert_eq!(code, 0, "{}", err.text());
    let c = Config::load(home.path()).unwrap();
    assert_eq!(format!("{:?}", c.approvals.mode), "Smart");
    assert!(!c.tools.enabled && !c.tools.envs && !c.skills.agent_create);
}
