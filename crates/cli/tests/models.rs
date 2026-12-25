//! `neo models`, `neo models update --file` et `neo doctor --models` contre un provider joué ici.

use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::{routing::get, Json, Router};
use neo_cli::args::ModelsAction;
use neo_cli::render::{sink, Sink};
use serde_json::{json, Value};

#[derive(Clone, Default)]
struct Paper(Arc<Mutex<Vec<u8>>>);

impl Write for Paper {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Paper {
    fn out(&self) -> Sink {
        sink(self.clone())
    }
    fn take(&self) -> String {
        String::from_utf8(std::mem::take(&mut *self.0.lock().unwrap())).unwrap()
    }
}

async fn provider() -> String {
    let list = json!({"data": [{"id": "road-3"}, {"id": "road-3-mini"}]});
    let app = Router::new().route("/v1/models", get(move || async move { Json(list) }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await });
    format!("http://{at}/v1")
}

fn catalog() -> Value {
    let mut models = serde_json::Map::new();
    for i in 0..60 {
        models.insert(format!("filler-{i}"), json!({}));
    }
    models.insert(
        "road-3".into(),
        json!({
            "tool_call": true,
            "reasoning_options": [{"type": "effort", "values": ["low", "high", "max"]}],
            "limit": {"context": 700_000},
            "cost": {"input": 1.5, "output": 6},
        }),
    );
    json!({"openai": {"models": models}})
}

#[tokio::test]
async fn the_models_are_listed_updated_and_checked() {
    let home = tempfile::tempdir().unwrap();
    let url = provider().await;
    std::fs::write(
        home.path().join("config.yaml"),
        format!(
            "default_model: road\nproviders:\n  acme:\n    base_url: {url}\nmodels:\n  \
             road: {{provider: acme, model: road-3}}\n  old: {{provider: acme, model: road-2}}\n"
        ),
    )
    .unwrap();
    let paper = Paper::default();
    let run = |a| neo_cli::models::run(home.path(), a, paper.out());

    assert_eq!(run(None).await.unwrap(), 0);
    let text = paper.take();
    assert!(text.contains("* road"), "{text}");
    assert!(text.contains("model data: built in"), "{text}");

    let file = home.path().join("api.json");
    std::fs::write(&file, catalog().to_string()).unwrap();
    let update = |file: Option<String>, reset| Some(ModelsAction::Update { file, reset });
    let path = file.to_str().map(str::to_owned);
    assert_eq!(run(update(path, false)).await.unwrap(), 0);
    let text = paper.take();
    assert!(text.starts_with("61 models read from"), "{text}");
    let row = text.lines().find(|l| l.contains("* road")).unwrap();
    for part in ["acme/road-3", "700k", "$1.5 / $6", "low high max"] {
        assert!(row.contains(part), "{part}: {row}");
    }

    // Ce qui n'est pas le catalogue ne remplace rien.
    std::fs::write(&file, "{}").unwrap();
    let path = file.to_str().map(str::to_owned);
    assert!(run(update(path, false)).await.is_err());
    assert!(home.path().join("model_catalog.json").is_file());

    neo_cli::models::doctor(home.path(), true, paper.out())
        .await
        .unwrap();
    let text = paper.take();
    assert!(
        text.contains("[warn] old: acme no longer lists road-2; closest: road-3\n"),
        "{text}"
    );
    assert!(!text.contains("road:"), "{text}");

    assert_eq!(run(update(None, true)).await.unwrap(), 0);
    assert!(!home.path().join("model_catalog.json").exists());
}
