//! `neo models`, `neo models update`, `neo doctor --models` and `neo doctor --live`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use neo_core::llm::Levels;
use neo_core::model_catalog::{self, CATALOG_FILE, CATALOG_URL};
use neo_store::config::Config;

use crate::args::ModelsAction;
use crate::backup::{line, Level};
use crate::engine::Engine;
use crate::render::{put, Sink};
use crate::term::Terminal;
use crate::{cli_err, CliError, Result};

pub async fn run(home: &Path, action: Option<ModelsAction>, out: Sink) -> Result<u8> {
    model_catalog::use_home(home);
    match action {
        None | Some(ModelsAction::List) => list(home, &out),
        Some(ModelsAction::Update { reset: true, .. }) => {
            match std::fs::remove_file(home.join(CATALOG_FILE)) {
                Ok(()) => put(&out, "forgotten: neo uses its built-in tables again\n"),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => put(
                    &out,
                    "nothing was downloaded: neo uses its built-in tables\n",
                ),
                Err(e) => return Err(cli_err(e)),
            }
            Ok(0)
        }
        Some(ModelsAction::Update { file, .. }) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            let read = match &file {
                Some(f) => {
                    let body = std::fs::read(f).map_err(|e| CliError(format!("{f}: {e}")))?;
                    model_catalog::read(&body, now)
                }
                None => model_catalog::download(CATALOG_URL, now).await,
            };
            let kept = read.and_then(|c| c.save(home)).map_err(CliError)?;
            put(
                &out,
                &format!(
                    "{} models read from {}; config.yaml still wins\n\n",
                    kept.models,
                    file.as_deref().unwrap_or("models.dev")
                ),
            );
            list(home, &out)
        }
    }
}

fn day(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0).map_or(String::new(), |d| {
        d.with_timezone(&chrono::Local)
            .format("%Y-%m-%d")
            .to_string()
    })
}

/// `1000000` → `1M`, `262144` → `262k`.
fn tokens(n: u64) -> String {
    match n {
        1_000_000.. if n % 1_000_000 < 50_000 => format!("{}M", n / 1_000_000),
        1_000_000.. => format!("{:.1}M", n as f64 / 1e6),
        1000.. => format!("{}k", n / 1000),
        _ => n.to_string(),
    }
}

/// `3.0` → `$3`, `0.15` → `$0.15`.
fn dollars(p: f64) -> String {
    let s = format!("{p:.4}");
    format!("${}", s.trim_end_matches('0').trim_end_matches('.'))
}

fn list(home: &Path, out: &Sink) -> Result<u8> {
    let config = Config::load(home).map_err(cli_err)?;
    let providers = config.effective_providers();
    let mut rows = Vec::new();
    for (alias, m) in config.effective_models() {
        let provider = providers.get(&m.provider);
        let engine = provider.is_some_and(|p| neo_store::config::is_engine_kind(&p.kind));
        let host = provider
            .and_then(|p| reqwest::Url::parse(&p.base_url).ok())
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        let effort = if engine {
            // Its own program knows them; asking it would start it.
            "its own".to_owned()
        } else if let Some(l) = &m.reasoning_levels {
            l.join(" ")
        } else {
            match neo_core::llm::table_levels(&host, &m.model) {
                Levels::Known(l) => l.join(" "),
                _ => "-".to_owned(),
            }
        };
        let price = config.model_price(&alias).map_or("-".to_owned(), |p| {
            format!("{} / {}", dollars(p.input), dollars(p.output))
        });
        let mark = if config.default_model.as_deref() == Some(alias.as_str()) {
            "*"
        } else {
            " "
        };
        rows.push([
            format!("{mark} {alias}"),
            format!("{}/{}", m.provider, m.model),
            tokens(config.model_meta(&alias).context_window),
            price,
            effort,
        ]);
    }
    if rows.is_empty() {
        put(out, "no model is declared (neo setup)\n");
        return Ok(0);
    }
    let head = [
        "  name",
        "provider/model",
        "context",
        "$ in / out",
        "effort",
    ]
    .map(str::to_owned);
    rows.insert(0, head);
    let width = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let widths: Vec<usize> = (0..4).map(width).collect();
    for r in &rows {
        let mut text = String::new();
        for (cell, w) in r.iter().zip(&widths) {
            text.push_str(&format!("{cell:<w$}  "));
        }
        put(out, &format!("{text}{}\n", r[4]));
    }
    let source = match model_catalog::current() {
        Some(c) => format!("models.dev, {}", day(c.fetched_at)),
        None => "built in; `neo models update` reads newer ones".to_owned(),
    };
    put(out, &format!("\nmodel data: {source}\n"));
    Ok(0)
}

/// `neo doctor`, and with `models` what each provider says of its declared models.
pub async fn doctor(home: &Path, models: bool, out: Sink) -> Result<u8> {
    let code = crate::backup::doctor_in(home, out.clone()).await?;
    if !models {
        return Ok(code);
    }
    let Ok(config) = Config::load(home) else {
        return Ok(code);
    };
    let mut failed = false;
    for c in neo_server::model_check::run(&config, home).await {
        let level = match c.level {
            "ok" => Level::Ok,
            "warn" => Level::Warn,
            _ => Level::Fail,
        };
        failed |= matches!(level, Level::Fail);
        line(&out, &level, &c.text);
    }
    Ok(code.max(u8::from(failed)))
}

fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// `neo doctor --network`: the hosts the configuration needs, checked from where each is reached;
/// with `export`, only listed. 1 if one fails.
pub async fn network(home: &Path, export: Option<&str>, out: Sink) -> Result<u8> {
    let config = Engine::load_config(home)?;
    let needs = neo_server::netcheck::needs(&config, home);
    if let Some(format) = export {
        if format == "json" {
            put(
                &out,
                &format!(
                    "{}\n",
                    serde_json::to_string_pretty(&needs)
                        .map_err(|e| crate::CliError(e.to_string()))?
                ),
            );
        } else {
            put(&out, &neo_server::netcheck::table(&needs));
        }
        return Ok(0);
    }
    let wait = Duration::from_secs(3);
    let tools = neo_server::app::connect_tools(&config, home, wait).await;
    let mcp = neo_server::app::connect_mcp(&config, wait).await;
    let checked = neo_server::netcheck::check(needs, tools.as_deref(), mcp.as_deref()).await;
    let mut failed = false;
    for c in checked {
        let level = match c.level {
            "ok" => Level::Ok,
            "warn" => Level::Warn,
            _ => Level::Fail,
        };
        failed |= matches!(level, Level::Fail);
        line(&out, &level, &c.text);
    }
    Ok(u8::from(failed))
}

/// `neo doctor --live` : se sert de chaque accès pour de vrai, quelques-uns à la fois, dans l'ordre de la liste.
pub async fn live(home: &Path, term: Arc<dyn Terminal>, out: Sink) -> Result<u8> {
    let mut config = Engine::load_config(home)?;
    // Aucun serveur MCP n'est essayé : inutile de les démarrer.
    config.mcp.enabled = false;
    let engine = Engine::with_config(config, home, term).await?;
    let code = try_all(&engine.state, &out).await;
    engine.shutdown().await;
    Ok(code)
}

/// Les essais de [`neo_server::live_check`], affichés à mesure ; 1 si l'un échoue.
pub async fn try_all(state: &neo_server::AppState, out: &Sink) -> u8 {
    let plan = neo_server::live_check::plan(state, None).await;
    let models = plan.items.iter().filter(|i| i.kind == "model").count();
    put(
        out,
        &format!(
            "\nReal tries: {}, one short question each",
            plural(models, "model")
        ),
    );
    match plan.items.len() - models {
        0 => put(out, ".\n"),
        n => put(out, &format!("; {}, read only.\n", plural(n, "account"))),
    }
    let mut tries = futures::stream::iter(&plan.items)
        .map(|i| neo_server::live_check::run(state, None, &i.id))
        .buffered(4);
    let (mut failed, mut usd, mut unpriced) = (0, 0.0, 0);
    while let Some(o) = tries.next().await {
        let Some(o) = o else { continue };
        let level = match o.level {
            "ok" => Level::Ok,
            "warn" => Level::Warn,
            _ => Level::Fail,
        };
        failed += usize::from(matches!(level, Level::Fail));
        match o.usd {
            Some(v) => usd += v,
            None => unpriced += usize::from(o.kind == "model" && o.level != "fail"),
        }
        line(out, &level, &o.text);
    }
    for s in &plan.skipped {
        let why = match s.kind {
            "image" => "it would cost an image",
            "video" => "it would cost a video",
            _ => "run by an external program",
        };
        put(out, &format!("[skip] {}: {why}\n", s.name));
    }
    let works = plan.items.len() - failed;
    let mut end = format!("\n{works}/{} work; cost: ${usd:.4}", plan.items.len());
    if unpriced > 0 {
        end.push_str(&format!(" ({} without a price)", plural(unpriced, "model")));
    }
    put(out, &format!("{end}\n"));
    u8::from(failed > 0)
}
