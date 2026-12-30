//! What the search by meaning brings, and what it costs, measured with a real model (see `scripts/semantic/README.md`).
//!
//! - `semantic_measure quality <questions.json> <folder> <address> <model> [question prefix] [document prefix]`
//! - `semantic_measure load <documents> <address> <model>`
//!
//! The documents are read by the code of the tools daemon and the vectors go through a real SQLite database; only the
//! socket between the two processes is missing.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use neo_server::semantic::{Documents, Semantic};
use neo_store::config::Config;
use neo_store::Store;
use neo_tools::daemon::files::run_file_tool;
use neo_tools::daemon::workspace::{Stop, WorkspaceRoot};
use neo_tools::proxy::ByMeaning;
use serde_json::{json, Value};

const SESSION: &str = "fs-host";

struct Daemon(WorkspaceRoot);

impl Daemon {
    fn run(&self, args: Value, max: usize) -> Result<String, String> {
        let o = run_file_tool(&self.0, SESSION, "search_files", args, max, &Stop::none());
        if o.ok {
            Ok(o.content)
        } else {
            Err(o.content)
        }
    }
}

#[async_trait::async_trait]
impl Documents for Daemon {
    async fn ask(&self, _session: &str, args: Value) -> Result<Value, String> {
        let text = self.run(args, 256 * 1024)?;
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }

    async fn workspace(&self, _session: &str) -> Option<neo_tools::client::WorkspaceRoute> {
        None
    }
}

/// `VmHWM` or `VmRSS` of this process, in MiB.
fn memory(what: &str) -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find(|l| l.starts_with(what));
    let kib = line.and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok());
    kib.unwrap_or(0.0) / 1024.0
}

/// MiB of the database, once its log is in it.
fn disk(db: &Path) -> f64 {
    let c = rusqlite::Connection::open(db).unwrap();
    c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    std::fs::metadata(db).unwrap().len() as f64 / 1_048_576.0
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (path, to) = (e.path(), to.join(e.file_name()));
        if path.is_dir() {
            copy(&path, &to);
        } else if path.extension().is_some_and(|x| x == "md") {
            std::fs::copy(&path, &to).unwrap();
        }
    }
}

struct Bench {
    _dir: tempfile::TempDir,
    db: PathBuf,
    daemon: Arc<Daemon>,
    semantic: Arc<Semantic>,
}

impl Bench {
    fn new(address: &str, model: &str, prefixes: (&str, &str), fill: impl Fn(&Path)) -> Bench {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir(&ws).unwrap();
        let root = WorkspaceRoot::open(&ws, 1 << 30).unwrap();
        fill(&ws.join(SESSION));
        let text = json!({
            "providers": {"m": {"kind": "openai-compatible", "base_url": address, "api_key_env": ""}},
            "semantic": {
                "enabled": true, "provider": "m", "model": model, "max_tokens_per_day": 0, "timeout_ms": 20000,
                "query_prefix": prefixes.0, "document_prefix": prefixes.1,
            },
        });
        std::fs::write(dir.path().join("config.yaml"), text.to_string()).unwrap();
        let config = Arc::new(Config::load(dir.path()).unwrap());
        let db = dir.path().join("neo.db");
        let store = Store::open(&db).unwrap();
        let daemon = Arc::new(Daemon(root));
        let redact: neo_core::redact::RedactFn = Arc::new(neo_core::redact::redact_patterns);
        let home = dir.path().to_path_buf();
        let semantic = Semantic::new(config, home, store, daemon.clone(), redact).unwrap();
        Bench {
            _dir: dir,
            db,
            daemon,
            semantic,
        }
    }

    async fn search(&self, question: &str, meaning: bool) -> (String, Option<String>) {
        let mut args = json!({"target": "documents", "pattern": question, "limit": 8});
        let said = match meaning {
            true => self.semantic.rank(SESSION, &mut args).await,
            false => None,
        };
        (self.daemon.run(args, 48 * 1024).unwrap(), said)
    }
}

/// The rank, from 1, of the first passage that holds one of the wanted texts.
fn rank(answer: &str, want: &[String]) -> Option<usize> {
    let flat = |s: &str| {
        let words: Vec<&str> = s.split_whitespace().collect();
        words.join(" ").to_lowercase()
    };
    let mut parts: Vec<String> = Vec::new();
    for line in answer.lines() {
        if line.starts_with(&format!("{}. [", parts.len() + 1)) {
            parts.push(String::new());
        }
        if let Some(p) = parts.last_mut() {
            p.push_str(line);
            p.push('\n');
        }
    }
    let found = |p: &String| want.iter().any(|w| flat(p).contains(&flat(w)));
    parts.iter().position(found).map(|i| i + 1)
}

async fn quality(a: &[String]) {
    let questions: Vec<Value> = serde_json::from_slice(&std::fs::read(&a[0]).unwrap()).unwrap();
    let prefix = |i: usize| a.get(i).map_or("", String::as_str);
    let from = PathBuf::from(&a[1]);
    let b = Bench::new(&a[2], &a[3], (prefix(4), prefix(5)), |ws| copy(&from, ws));
    b.search("neo", true).await;
    let t = Instant::now();
    b.semantic.pass().await;
    let status = b.semantic.status().await.unwrap();
    println!("indexed in {:.0?}: {status}", t.elapsed());
    let mut rows: Vec<(String, [f64; 7])> = Vec::new();
    for q in &questions {
        let text = |k: &str| q[k].as_str().unwrap_or_default().to_owned();
        let want: Vec<String> = serde_json::from_value(q["want"].clone()).unwrap();
        let ask = text("ask");
        let (words, _) = b.search(&ask, false).await;
        let (both, said) = b.search(&ask, true).await;
        assert!(said.is_none(), "{said:?}");
        let (w, m) = (rank(&words, &want), rank(&both, &want));
        if w != m {
            println!("  {ask:?}: {w:?} -> {m:?}");
        }
        let hit = |r: Option<usize>, n: usize| f64::from(u8::from(r.is_some_and(|r| r <= n)));
        let one = [1, 3, 8].map(|n| [hit(w, n), hit(m, n)]).concat();
        for key in [format!("{:8} {}", text("kind"), text("lang")), "all".into()] {
            let i = rows.iter().position(|r| r.0 == key).unwrap_or_else(|| {
                rows.push((key, [0.0; 7]));
                rows.len() - 1
            });
            rows[i].1[0] += 1.0;
            (1..7).for_each(|k| rows[i].1[k] += one[k - 1]);
        }
    }
    println!("found by words -> with the meaning");
    println!("             n       first        in the 3 first   in the page (8)");
    for (key, r) in rows {
        let p = |i: usize| {
            format!(
                "{:3.0} % -> {:3.0} %",
                100.0 * r[i] / r[0],
                100.0 * r[i + 1] / r[0]
            )
        };
        println!("{key:11} {:3}   {}   {}   {}", r[0], p(1), p(3), p(5));
    }
}

async fn load(a: &[String]) {
    let n: usize = a[0].parse().unwrap();
    // Texts of about three passages, all different.
    let words = "contrat facture réunion budget projet client livraison garantie loyer assurance salaire congé rapport \
                 formation machine entretien commande stock usine transport énergie sécurité audit banque impôt recette";
    let words: Vec<&str> = words.split_whitespace().collect();
    let b = Bench::new(&a[1], &a[2], ("", ""), |ws| {
        std::fs::create_dir_all(ws).unwrap();
        let mut seed = 1u64;
        for i in 0..n {
            let mut text = format!("# Document {i}\n\n");
            while text.len() < 2400 {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                text.push_str(words[(seed >> 33) as usize % words.len()]);
                text.push(if (seed >> 50).is_multiple_of(12) {
                    '\n'
                } else {
                    ' '
                });
            }
            std::fs::write(ws.join(format!("doc-{i:04}.md")), text).unwrap();
        }
    });
    b.search("neo", true).await;
    let (disk_before, before) = (disk(&b.db), memory("VmRSS"));
    let t = Instant::now();
    b.semantic.pass().await;
    let took = t.elapsed();
    println!(
        "indexed in {took:.1?}: {}",
        b.semantic.status().await.unwrap()
    );
    let t = Instant::now();
    b.semantic.pass().await;
    println!("a pass with nothing new: {:.0?}", t.elapsed());
    println!("database: +{:.1} MiB", disk(&b.db) - disk_before);
    for meaning in [false, true] {
        let mut took: Vec<f64> = Vec::new();
        for i in 0..20 {
            let t = Instant::now();
            let (_, said) = b.search(&format!("garantie du contrat {i}"), meaning).await;
            assert!(said.is_none(), "{said:?}");
            took.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        took.sort_by(f64::total_cmp);
        let with = if meaning {
            "with the meaning"
        } else {
            "by words"
        };
        println!(
            "search {with}: {:.0} ms, {:.0} ms at worst",
            took[10], took[19]
        );
    }
    let (now, most) = (memory("VmRSS"), memory("VmHWM"));
    println!(
        "memory of this process: {before:.0} MiB before, {now:.0} MiB now, {most:.0} MiB at most"
    );
}

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("quality") if a.len() >= 5 => quality(&a[1..]).await,
        Some("load") if a.len() == 4 => load(&a[1..]).await,
        _ => eprintln!("see the top of crates/server/examples/semantic_measure.rs"),
    }
}
