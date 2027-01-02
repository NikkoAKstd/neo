//! `neo eval FICHIER.yaml` : des cas de test pour un prompt, un skill ou un agent. Chaque cas envoie
//! un message dans une session NEUVE (supprimée ensuite, sauf `--keep`), puis vérifie la réponse et les
//! outils appelés. À lancer sur un modèle bon marché avant d'activer un skill ou un agent personnalisé.
//!
//! ```yaml
//! model: rapide              # facultatif : le modèle des cas (sinon celui du profil)
//! models: [rapide, local]    # facultatif : les mêmes cas sur chacun, comparés
//! cases:
//!   - name: capitale
//!     message: "Quelle est la capitale de la France ?"
//!     then: ["Et celle de l'Italie ?"]   # facultatif : la suite de la conversation ; `expect` porte sur la fin
//!     expect:
//!       contains: [Paris]            # chacun doit apparaître dans la réponse
//!       not_contains: [Lyon]
//!       matches: "(?i)paris"         # une expression régulière
//!       ignore_case: true            # pour contains / not_contains
//!       tools_called: [read_file]    # chacun doit avoir été appelé
//!       tools_not_called: [terminal]
//!       max_tool_calls: 5
//!       no_tool_errors: true
//! ```
//!
//! Sans `--yolo`, une action qui demande une approbation est refusée (aucune personne pour répondre) :
//! un eval ne modifie rien sans qu'on l'ait voulu. Code de sortie : 0 tous réussis (en comparaison : par un modèle
//! au moins), 1 un cas échoue, 2 fichier illisible.
//!
//! `format: 2` turns the file into a versioned benchmark (see [`bench`]): each run has a data folder and a
//! working folder of its own, filled from fixtures, and deterministic validators ([`checks`]) read what it left.

mod bench;
pub mod checks;

use std::collections::BTreeMap;
use std::sync::Arc;

use neo_core::AgentEvent;
use neo_store::Spent;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::chat::{Chat, ChatOpts};
use crate::engine::Engine;
use crate::render::{put, Sink};
use crate::term::Terminal;
use crate::{CliError, Result};

const MAX_CASES: usize = 200;
const MAX_FILE_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Expect {
    pub contains: Vec<String>,
    pub not_contains: Vec<String>,
    pub matches: Option<String>,
    pub ignore_case: bool,
    pub tools_called: Vec<String>,
    pub tools_not_called: Vec<String>,
    pub max_tool_calls: Option<u32>,
    pub no_tool_errors: bool,
    pub calls: Vec<checks::CallCheck>,
    /// The next four need `format: 2`.
    pub files: Vec<checks::FileCheck>,
    pub unchanged: Vec<String>,
    pub commands: Vec<checks::CommandCheck>,
    pub max_approvals: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub name: String,
    pub message: String,
    /// Les messages suivants de la même conversation : la réponse vérifiée est la dernière, les outils sont comptés sur
    /// tous.
    #[serde(default)]
    pub then: Vec<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub expect: Expect,
    /// `format: 2`: a folder next to the file, copied into the folder of each run.
    #[serde(default)]
    pub fixtures: Option<String>,
    /// `format: 2`: files written into the folder of each run (path: content).
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    /// `format: 2`: needs the real setup (accounts, connectors, data): run only with `--allow-external`.
    #[serde(default)]
    pub external: bool,
    /// `format: 2`: what `judge_model` is asked about the answer. Reported apart, never part of pass or fail.
    #[serde(default)]
    pub judge: Option<String>,
    /// `format: 2`: the run is stopped after this many seconds (900).
    #[serde(default)]
    pub max_seconds: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct EvalFile {
    pub model: Option<String>,
    /// Les modèles à comparer (`-m a,b` les remplace).
    pub models: Vec<String>,
    pub profile: Option<String>,
    pub cases: Vec<Case>,
    /// 1 (absent): test cases on your own setup. 2: a benchmark.
    pub format: Option<u32>,
    /// `format: 2`: the name of the benchmark and its revision: only runs of the same one are compared.
    pub benchmark: Option<String>,
    pub version: Option<u32>,
    /// `format: 2`: the configurations every case is run on.
    pub configs: Vec<bench::Setup>,
    pub judge_model: Option<String>,
}

impl Expect {
    /// Says something that no model decides.
    fn is_empty(&self) -> bool {
        *self == Expect::default()
    }
}

/// Lit et contrôle un fichier d'eval.
pub fn parse(text: &str) -> std::result::Result<EvalFile, String> {
    let f: EvalFile = serde_saphyr::from_str(text).map_err(|e| e.to_string())?;
    if f.cases.is_empty() {
        return Err("no case: `cases` is empty".into());
    }
    if f.cases.len() > MAX_CASES {
        return Err(format!("at most {MAX_CASES} cases"));
    }
    let mut seen = std::collections::HashSet::new();
    for c in &f.cases {
        if c.name.trim().is_empty() || c.message.trim().is_empty() {
            return Err("every case needs a `name` and a `message`".into());
        }
        if !seen.insert(c.name.as_str()) {
            return Err(format!("two cases are named {:?}", c.name));
        }
        if let Some(re) = &c.expect.matches {
            regex::Regex::new(re)
                .map_err(|e| format!("case {:?}: `matches` is not a valid regex: {e}", c.name))?;
        }
    }
    bench::validate(&f)?;
    Ok(f)
}

/// Ce qu'un tour a produit, pour les vérifications.
#[derive(Debug, Default, Clone)]
pub struct Observed {
    pub reply: String,
    /// Les noms des outils appelés, dans l'ordre.
    pub tools: Vec<String>,
    pub tool_errors: u32,
    pub calls: Vec<checks::Called>,
}

impl Observed {
    fn tool(&mut self, name: String, args: &Value, seconds: f64, result: &str, error: bool) {
        self.tools.push(name.clone());
        self.tool_errors += u32::from(error);
        self.calls.push(checks::Called {
            name,
            args: args.to_string(),
            ok: !error,
            seconds,
            error: error.then(|| result.chars().take(300).collect()),
        });
    }
}

/// Les attentes qui ne sont pas tenues (vide : le cas réussit).
pub fn check(e: &Expect, o: &Observed) -> Vec<String> {
    let norm = |s: &str| {
        if e.ignore_case {
            s.to_lowercase()
        } else {
            s.to_owned()
        }
    };
    let reply = norm(&o.reply);
    let mut fails = Vec::new();
    for w in &e.contains {
        if !reply.contains(&norm(w)) {
            fails.push(format!("the reply does not contain {w:?}"));
        }
    }
    for w in &e.not_contains {
        if reply.contains(&norm(w)) {
            fails.push(format!("the reply contains {w:?}"));
        }
    }
    if let Some(re) = &e.matches {
        match regex::Regex::new(re) {
            Ok(r) if !r.is_match(&o.reply) => {
                fails.push(format!("the reply does not match /{re}/"))
            }
            Err(_) => fails.push(format!("invalid regex /{re}/")),
            _ => {}
        }
    }
    for t in &e.tools_called {
        if !o.tools.contains(t) {
            fails.push(format!("the tool {t:?} was not called"));
        }
    }
    for t in &e.tools_not_called {
        if o.tools.contains(t) {
            fails.push(format!("the tool {t:?} was called"));
        }
    }
    if let Some(max) = e.max_tool_calls {
        if o.tools.len() as u32 > max {
            fails.push(format!("{} tool calls (at most {max})", o.tools.len()));
        }
    }
    if e.no_tool_errors && o.tool_errors > 0 {
        fails.push(format!("{} tool call(s) failed", o.tool_errors));
    }
    fails.extend(checks::calls(&e.calls, &o.calls));
    fails
}

pub struct EvalOpts {
    pub json: bool,
    pub yolo: bool,
    pub keep: bool,
    /// Ne lance que les cas dont le nom contient ce texte.
    pub only: Option<String>,
    /// Les modèles à essayer, à la place de ceux du fichier.
    pub models: Vec<String>,
    /// Le résultat `--json` d'un lancement précédent, à comparer.
    pub against: Option<String>,
    /// The next four need `format: 2`.
    pub repeat: u32,
    /// No case starts once this many US dollars are spent (test cases only).
    pub max_cost: Option<f64>,
    /// Runs at work at the same time.
    pub jobs: u32,
    pub allow_commands: bool,
    pub no_sandbox: bool,
    pub allow_external: bool,
    /// Where `results.json` and `summary.md` are written.
    pub out_dir: Option<String>,
}

/// Le nombre de modèles comparés en une fois.
const MAX_MODELS: usize = 8;

/// Un cas, joué une fois.
struct Played {
    failures: Vec<String>,
    observed: Observed,
    ms: u64,
    used: Spent,
    /// `None` : un modèle qui a servi n'a pas de prix connu.
    usd: Option<f64>,
    session: String,
    /// How many times the case was played, and passed (`--repeat`).
    runs: u32,
    runs_passed: u32,
}

impl Played {
    /// `PASS`, `FAIL`, or `FLAKY 2/3` for a case that passes only sometimes.
    fn tag(&self) -> String {
        match self.runs_passed {
            n if n == self.runs => "PASS".to_owned(),
            0 => "FAIL".to_owned(),
            n => format!("FLAKY {n}/{}", self.runs),
        }
    }

    /// Another run of the same case: costs and times add up, and one failure fails the case.
    fn add(&mut self, next: Played) {
        self.runs += next.runs;
        self.runs_passed += next.runs_passed;
        self.ms += next.ms;
        self.used.input += next.used.input;
        self.used.output += next.used.output;
        self.used.cached += next.used.cached;
        self.usd = self.usd.zip(next.usd).map(|(a, b)| a + b);
        // The first run that fails is the one shown.
        if self.failures.is_empty() && !next.failures.is_empty() {
            self.failures = next.failures;
            self.observed = next.observed;
            self.session = next.session;
        }
    }
}

/// Le total d'un modèle sur tous les cas.
#[derive(Debug, Default, Clone, PartialEq)]
struct Tally {
    model: String,
    passed: usize,
    cases: usize,
    ms: u64,
    used: Spent,
    usd: Option<f64>,
}

impl Tally {
    fn new(model: &str) -> Tally {
        Tally {
            model: model.to_owned(),
            usd: Some(0.0),
            ..Tally::default()
        }
    }

    fn add(&mut self, p: &Played) {
        self.cases += 1;
        self.passed += usize::from(p.failures.is_empty());
        self.ms += p.ms;
        self.used.input += p.used.input;
        self.used.output += p.used.output;
        self.used.cached += p.used.cached;
        self.usd = self.usd.zip(p.usd).map(|(a, b)| a + b);
    }

    fn json(&self) -> Value {
        json!({
            "model": self.model,
            "passed": self.passed,
            "failed": self.cases - self.passed,
            "average_ms": self.ms / self.cases.max(1) as u64,
            "input_tokens": self.used.input,
            "cached_tokens": self.used.cached,
            "output_tokens": self.used.output,
            "cost_usd": self.usd,
        })
    }
}

/// Why no further case starts under `--max-cost`; `None`: go on. A model without a known price cannot be counted.
fn over_budget(limit: Option<f64>, spent: Option<f64>) -> Option<String> {
    let limit = limit?;
    match spent {
        None => {
            Some("no price is known for a model that answered: --max-cost cannot be held".into())
        }
        Some(s) if s >= limit => Some(format!("{} spent, at or above --max-cost", cost(Some(s)))),
        Some(_) => None,
    }
}

/// [`play`], `opts.repeat` times: what an agent does varies from one run to the next.
async fn played(
    case: &Case,
    model: Option<String>,
    only_it: bool,
    profile: Option<String>,
    opts: &EvalOpts,
    engine: &Arc<Engine>,
    term: &Arc<dyn Terminal>,
) -> Played {
    let one = || {
        play(
            case,
            model.clone(),
            only_it,
            profile.clone(),
            opts,
            engine,
            term,
        )
    };
    let mut all = one().await;
    for _ in 1..opts.repeat {
        all.add(one().await);
    }
    all
}

/// Joue un cas dans une session neuve. `model` : celui du cas, déjà choisi ; `only_it` : une réponse d'un modèle de
/// repli est un échec, elle ne dit rien du modèle comparé.
async fn play(
    case: &Case,
    model: Option<String>,
    only_it: bool,
    profile: Option<String>,
    opts: &EvalOpts,
    engine: &Arc<Engine>,
    term: &Arc<dyn Terminal>,
) -> Played {
    let quiet = || crate::render::sink(std::io::sink());
    let chat_opts = ChatOpts {
        profile,
        model: model.clone(),
        yolo: opts.yolo,
        quiet: true,
        output: crate::json_out::OutputFormat::Text,
        ..ChatOpts::default()
    };
    let started = std::time::Instant::now();
    let mut observed = Observed::default();
    let mut problem: Option<String> = None;
    let mut session = String::new();
    match Chat::start(engine.clone(), term.clone(), quiet(), quiet(), chat_opts).await {
        Err(e) => problem = Some(e.to_string()),
        Ok(mut chat) => {
            session = chat.session.id.0.clone();
            for message in std::iter::once(&case.message).chain(&case.then) {
                let r = chat
                    .run_events(message, CancellationToken::new(), &mut |ev| match ev {
                        AgentEvent::MessageComplete { text, .. } => observed.reply = text,
                        AgentEvent::ToolComplete {
                            name,
                            args,
                            duration_s,
                            result,
                            error,
                            ..
                        } => observed.tool(name, &args, duration_s, &result, error),
                        _ => {}
                    })
                    .await;
                problem = match r {
                    Ok(Ok(neo_core::TurnOutcome::Completed { .. })) => continue,
                    Ok(Ok(_)) => Some("the turn was interrupted".into()),
                    Ok(Err(e)) => Some(format!("the turn failed: {e}")),
                    Err(e) => Some(e.to_string()),
                };
                break;
            }
        }
    }
    let ms = started.elapsed().as_millis() as u64;
    let id = neo_store::SessionId(session.clone());
    let used = engine
        .state
        .store
        .session_models_usage(&id)
        .await
        .unwrap_or_default();
    if !opts.keep && !session.is_empty() {
        let _ = engine.state.store.delete_session(&id).await;
    }
    let mut failures = match problem {
        Some(p) => vec![p],
        None => check(&case.expect, &observed),
    };
    if let Some(m) = model.filter(|_| only_it) {
        let routed = engine.config.auto_routing_for(&m).is_some();
        if !routed && !used.is_empty() && used.iter().all(|u| u.0 != m) {
            failures.push(format!("{} answered in its place", used[0].0));
        }
    }
    Played {
        runs: 1,
        runs_passed: u32::from(failures.is_empty()),
        failures,
        observed,
        ms,
        used: used.iter().fold(Spent::default(), |mut all, (_, s)| {
            all.input += s.input;
            all.output += s.output;
            all.cached += s.cached;
            all
        }),
        usd: used.iter().try_fold(0.0, |sum, (m, s)| {
            neo_store::ledger_usd(engine.config.model_price(m), s).map(|v| sum + v)
        }),
        session,
    }
}

/// `0.4 s`, `72 s`.
fn seconds(ms: u64) -> String {
    match ms {
        0..=9_949 => format!("{:.1} s", ms as f64 / 1000.0),
        _ => format!("{} s", (ms + 500) / 1000),
    }
}

/// `$0.0042`, `$1.27` ; `-` sans prix connu.
fn cost(usd: Option<f64>) -> String {
    match usd {
        None => "-".to_owned(),
        Some(v) if v > 0.0 && v < 0.0001 => "< $0.0001".to_owned(),
        Some(v) if v < 1.0 => format!("${v:.4}"),
        Some(v) => format!("${v:.2}"),
    }
}

/// `850`, `41.2k`, `1.30M`.
fn tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_949 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.2}M", n as f64 / 1e6),
    }
}

/// La part de l'entrée relue du cache du fournisseur.
fn share(used: &Spent) -> String {
    format!("{}%", used.cached.min(used.input) * 100 / used.input.max(1))
}

/// Les cas d'un lancement précédent (`neo eval --json`).
fn earlier(path: &str) -> Result<Vec<Value>> {
    let text = std::fs::read_to_string(path).map_err(|e| CliError(format!("{path}: {e}")))?;
    serde_json::from_str::<Value>(text.trim())
        .ok()
        .filter(|v| v["type"] == "eval")
        .and_then(|mut v| match v["cases"].take() {
            Value::Array(cases) => Some(cases),
            _ => None,
        })
        .ok_or_else(|| CliError(format!("{path}: not the result of `neo eval --json`")))
}

/// Le total des cas joués les deux fois. Une mesure absente d'un côté (`None`) ne se compare pas.
#[derive(Debug, Default, Clone, PartialEq)]
struct Side {
    passed: usize,
    ms: Option<f64>,
    input: Option<f64>,
    cached: Option<f64>,
    output: Option<f64>,
    usd: Option<f64>,
}

impl Side {
    fn of(cases: &[&Value]) -> Side {
        let sum = |key: &str| {
            cases
                .iter()
                .try_fold(0.0, |all, c| c[key].as_f64().map(|v| all + v))
        };
        Side {
            passed: cases.iter().filter(|c| c["passed"] == true).count(),
            ms: sum("duration_ms"),
            input: sum("input_tokens"),
            cached: sum("cached_tokens"),
            output: sum("output_tokens"),
            usd: sum("cost_usd"),
        }
    }

    fn json(&self) -> Value {
        json!({
            "passed": self.passed,
            "duration_ms": self.ms,
            "input_tokens": self.input,
            "cached_tokens": self.cached,
            "output_tokens": self.output,
            "cost_usd": self.usd,
        })
    }
}

/// Un lancement précédent et celui-ci, sur les cas qu'ils ont en commun (même nom, même modèle).
struct Change {
    cases: usize,
    /// Cas d'un seul des deux côtés, laissés de côté.
    alone: usize,
    before: Side,
    now: Side,
    /// Réussis avant, plus maintenant.
    broken: Vec<String>,
}

impl Change {
    fn between(before: &[Value], now: &[Value]) -> Change {
        let same = |a: &Value, b: &Value| {
            a["name"] == b["name"] && a["model"] == b["model"] && a["config"] == b["config"]
        };
        let pairs: Vec<(&Value, &Value)> = now
            .iter()
            .filter_map(|n| before.iter().find(|b| same(b, n)).map(|b| (b, n)))
            .collect();
        let (old, new): (Vec<&Value>, Vec<&Value>) = pairs.iter().copied().unzip();
        let name = |v: &Value| match v["config"].as_str().or(v["model"].as_str()) {
            Some(m) => format!("{}, {m}", v["name"].as_str().unwrap_or("")),
            None => v["name"].as_str().unwrap_or("").to_owned(),
        };
        Change {
            cases: pairs.len(),
            alone: before.len() + now.len() - 2 * pairs.len(),
            before: Side::of(&old),
            now: Side::of(&new),
            broken: pairs
                .iter()
                .filter(|(b, n)| b["passed"] == true && n["passed"] != true)
                .map(|(_, n)| name(n))
                .collect(),
        }
    }

    fn json(&self) -> Value {
        json!({
            "cases": self.cases,
            "before": self.before.json(),
            "now": self.now.json(),
            "no_longer_passed": self.broken,
        })
    }

    fn table(&self) -> String {
        if self.cases == 0 {
            return "\nNothing to compare: the earlier run has none of these cases.\n".to_owned();
        }
        let (b, n) = (&self.before, &self.now);
        let whole = |v: f64| tokens(v as u64);
        let line = |name: &str, b: Option<f64>, n: Option<f64>, show: &dyn Fn(f64) -> String| {
            let text = |v: Option<f64>| v.map_or("-".to_owned(), show);
            let change = match b.zip(n) {
                Some((b, n)) if b > 0.0 => format!("{:+.0}%", (n - b) / b * 100.0),
                _ => String::new(),
            };
            row(name, 10, &[text(b), text(n), change], &[9, 9, 6])
        };
        let part = |s: &Side| {
            s.cached
                .zip(s.input)
                .map(|(c, i)| if i > 0.0 { c * 100.0 / i } else { 0.0 })
        };
        let heads = ["before", "now", "change"].map(String::from);
        let mut out = format!("\n{}", row("", 10, &heads, &[9, 9, 6]));
        let passed = [b.passed, n.passed].map(|p| format!("{p}/{}", self.cases));
        out.push_str(&row("passed", 10, &passed, &[9, 9]));
        out.push_str(&line("tokens in", b.input, n.input, &whole));
        let cells = [part(b), part(n)].map(|p| p.map_or("-".to_owned(), |v| format!("{v:.0}%")));
        out.push_str(&row("from cache", 10, &cells, &[9, 9]));
        out.push_str(&line("tokens out", b.output, n.output, &whole));
        out.push_str(&line("cost", b.usd, n.usd, &|v| cost(Some(v))));
        out.push_str(&line("time", b.ms, n.ms, &|v| seconds(v as u64)));
        for name in &self.broken {
            out.push_str(&format!("no longer passes: {name}\n"));
        }
        if self.alone > 0 {
            out.push_str(&format!(
                "{} case(s) of only one of the two runs left out\n",
                self.alone
            ));
        }
        out
    }
}

/// Le moins cher de ceux qui tiennent tous les cas ; sans prix, le plus rapide.
fn choice(all: &[Tally]) -> String {
    let perfect: Vec<&Tally> = all.iter().filter(|t| t.passed == t.cases).collect();
    if perfect.is_empty() {
        let best = all.iter().map(|t| t.passed).max().unwrap_or(0);
        let names: Vec<&str> = all
            .iter()
            .filter(|t| t.passed == best && best > 0)
            .map(|t| t.model.as_str())
            .collect();
        return match names.is_empty() {
            true => "No model passes any case.".to_owned(),
            false => format!("No model passes every case; closest: {}.", names.join(", ")),
        };
    }
    if perfect.iter().all(|t| t.usd.is_some()) {
        let cheap = |a: &&&Tally, b: &&&Tally| {
            let usd = a.usd.unwrap_or(0.0).total_cmp(&b.usd.unwrap_or(0.0));
            usd.then(a.ms.cmp(&b.ms))
        };
        return perfect.iter().min_by(cheap).map_or(String::new(), |t| {
            format!("Cheapest that passes every case: {}.", t.model)
        });
    }
    perfect
        .iter()
        .min_by_key(|t| t.ms)
        .map_or(String::new(), |t| {
            format!("Fastest that passes every case: {}.", t.model)
        })
}

/// Une ligne de tableau ; la première colonne est à gauche, les autres sur `widths`.
fn row(first: &str, wide: usize, cells: &[String], widths: &[usize]) -> String {
    let mut out = format!("{first:<wide$}");
    for (c, w) in cells.iter().zip(widths) {
        out.push_str(&format!("  {c:<w$}"));
    }
    format!("{}\n", out.trim_end())
}

/// Les cas lus dans `path`, avec les filtres de `opts`.
fn load(path: &str) -> Result<EvalFile> {
    let meta = std::fs::metadata(path).map_err(|e| CliError(format!("{path}: {e}")))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(CliError(format!(
            "{path}: more than {MAX_FILE_BYTES} bytes"
        )));
    }
    let text = std::fs::read_to_string(path).map_err(|e| CliError(format!("{path}: {e}")))?;
    parse(&text).map_err(|e| CliError(format!("{path}: {e}")))
}

/// Lance le fichier ; rend le code de sortie.
pub async fn run(
    path: &str,
    opts: EvalOpts,
    engine: Arc<Engine>,
    term: Arc<dyn Terminal>,
    out: Sink,
) -> Result<u8> {
    let file = load(path)?;
    if file.format == Some(2) && opts.max_cost.is_some() {
        return Err(CliError(
            "--max-cost is for test cases, not benchmarks".into(),
        ));
    }
    if file.format == Some(2) {
        return bench::run(path, &file, &opts, &engine, &term, &out).await;
    }
    if !(1..=bench::MAX_REPEAT).contains(&opts.repeat) {
        return Err(CliError(format!(
            "--repeat is between 1 and {}",
            bench::MAX_REPEAT
        )));
    }
    if opts.max_cost.is_some_and(|m| !(m > 0.0 && m.is_finite())) {
        return Err(CliError("--max-cost is an amount above zero".into()));
    }
    if opts.allow_commands || opts.no_sandbox || opts.allow_external || opts.out_dir.is_some() {
        return Err(CliError(
            "--allow-commands, --allow-external and --out need a benchmark (`format: 2`)".into(),
        ));
    }
    let cases: Vec<&Case> = file
        .cases
        .iter()
        .filter(|c| opts.only.as_deref().is_none_or(|f| c.name.contains(f)))
        .collect();
    if cases.is_empty() {
        return Err(CliError("no case matches --only".into()));
    }
    // `-m` l'emporte sur le fichier, y compris sur le `model:` d'un cas.
    let asked = if opts.models.is_empty() {
        &file.models
    } else {
        &opts.models
    };
    let mut models: Vec<String> = Vec::new();
    for m in asked {
        // Un nom inconnu se dit avant le premier appel payant.
        let m = engine.validate_model(m.trim(), file.profile.as_deref())?;
        if !models.contains(&m) {
            models.push(m);
        }
    }
    if models.len() > MAX_MODELS {
        return Err(CliError(format!("at most {MAX_MODELS} models at a time")));
    }
    // Lu avant le premier appel payant.
    let before = opts.against.as_deref().map(earlier).transpose()?;
    if models.len() > 1 {
        return compare(&file, &cases, &models, &opts, before, &engine, &term, &out).await;
    }
    let mut records: Vec<Value> = Vec::new();
    let mut total = Tally::new("");
    let mut stopped: Option<(String, usize)> = None;
    let all_cases = cases.len();
    for (done, case) in cases.into_iter().enumerate() {
        if let Some(why) = over_budget(opts.max_cost, total.usd) {
            stopped = Some((why, all_cases - done));
            break;
        }
        let model = models
            .first()
            .or(case.model.as_ref())
            .or(file.model.as_ref())
            .cloned();
        let p = played(
            case,
            model,
            false,
            file.profile.clone(),
            &opts,
            &engine,
            &term,
        )
        .await;
        total.add(&p);
        if !opts.json {
            put(&out, &format!("{} {}\n", p.tag(), case.name));
            for f in &p.failures {
                put(&out, &format!("     - {f}\n"));
            }
        }
        records.push(record(case, None, &p, &opts));
    }
    let change = before.map(|b| Change::between(&b, &records));
    if opts.json {
        let mut v = total.json();
        let v = v.as_object_mut().map(std::mem::take).unwrap_or_default();
        let mut all = serde_json::Map::from_iter([("type".to_owned(), json!("eval"))]);
        all.extend(v.into_iter().filter(|(k, _)| k != "model"));
        all.insert("cases".into(), json!(records));
        if let Some((_, left)) = &stopped {
            all.insert("not_run".into(), json!(left));
        }
        if let Some(c) = change {
            all.insert("against".into(), c.json());
        }
        crate::json_out::put_line(&out, &Value::Object(all));
    } else {
        put(
            &out,
            &format!(
                "\n{}/{} passed   {} in ({} from the cache), {} out   {}\n",
                total.passed,
                total.cases,
                tokens(total.used.input),
                share(&total.used),
                tokens(total.used.output),
                cost(total.usd)
            ),
        );
        if let Some((why, left)) = &stopped {
            put(&out, &format!("Stopped: {why}. {left} case(s) not run.\n"));
        }
        if let Some(c) = change {
            put(&out, &c.table());
        }
    }
    Ok(u8::from(total.passed != total.cases || stopped.is_some()))
}

fn record(case: &Case, model: Option<&str>, p: &Played, opts: &EvalOpts) -> Value {
    let mut v = json!({
        "name": case.name,
        "passed": p.failures.is_empty(),
        "failures": p.failures,
        "reply": p.observed.reply,
        "tools": p.observed.tools,
        "duration_ms": p.ms,
        "input_tokens": p.used.input,
        "cached_tokens": p.used.cached,
        "output_tokens": p.used.output,
        "cost_usd": p.usd,
        "session_id": if opts.keep { json!(p.session) } else { Value::Null },
    });
    if p.runs > 1 {
        v["runs"] = json!(p.runs);
        v["runs_passed"] = json!(p.runs_passed);
    }
    if let Some(m) = model {
        v["model"] = json!(m);
    }
    v
}

/// Les mêmes cas sur chaque modèle : une ligne par cas, une par modèle, et celui à choisir. Code 0 dès qu'un modèle
/// tient tous les cas.
#[allow(clippy::too_many_arguments)]
async fn compare(
    file: &EvalFile,
    cases: &[&Case],
    models: &[String],
    opts: &EvalOpts,
    before: Option<Vec<Value>>,
    engine: &Arc<Engine>,
    term: &Arc<dyn Terminal>,
    out: &Sink,
) -> Result<u8> {
    let say = |text: &str| {
        if !opts.json {
            put(out, text);
        }
    };
    let longest = |names: &mut dyn Iterator<Item = &str>| {
        names
            .map(|n| n.chars().count())
            .max()
            .unwrap_or(0)
            .clamp(5, 40)
    };
    let wide = longest(&mut cases.iter().map(|c| c.name.as_str()));
    let widths: Vec<usize> = models.iter().map(|m| m.chars().count().max(11)).collect();
    say(&row("", wide, models, &widths));
    let mut tallies: Vec<Tally> = models.iter().map(|m| Tally::new(m)).collect();
    let mut records: Vec<Value> = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    let mut stopped: Option<(String, usize)> = None;
    for (done, case) in cases.iter().enumerate() {
        let spent = tallies
            .iter()
            .try_fold(0.0, |sum, t| t.usd.map(|v| sum + v));
        if let Some(why) = over_budget(opts.max_cost, spent) {
            stopped = Some((why, cases.len() - done));
            break;
        }
        let mut cells = Vec::new();
        for (m, tally) in models.iter().zip(&mut tallies) {
            let p = played(
                case,
                Some(m.clone()),
                true,
                file.profile.clone(),
                opts,
                engine,
                term,
            )
            .await;
            tally.add(&p);
            cells.push(format!("{} {}", p.tag(), seconds(p.ms)));
            failed.extend(
                p.failures
                    .iter()
                    .map(|f| format!("  {}, {m}: {f}\n", case.name)),
            );
            records.push(record(case, Some(m), &p, opts));
        }
        say(&row(&case.name, wide, &cells, &widths));
    }
    if !failed.is_empty() {
        say(&format!("\nFailures\n{}", failed.concat()));
    }
    if let Some((why, left)) = &stopped {
        say(&format!("\nStopped: {why}. {left} case(s) not run.\n"));
    }
    let picked = choice(&tallies);
    let wide = longest(&mut models.iter().map(String::as_str));
    let widths = [6, 13, 9, 10, 10, 10];
    let head = [
        "passed",
        "time per case",
        "tokens in",
        "from cache",
        "tokens out",
        "total cost",
    ]
    .map(String::from);
    say(&format!("\n{}", row("model", wide, &head, &widths)));
    for t in &tallies {
        let cells = [
            format!("{}/{}", t.passed, t.cases),
            seconds(t.ms / t.cases.max(1) as u64),
            tokens(t.used.input),
            share(&t.used),
            tokens(t.used.output),
            cost(t.usd),
        ];
        say(&row(&t.model, wide, &cells, &widths));
    }
    // A run cut short picks no model.
    if stopped.is_none() {
        say(&format!("\n{picked}\n"));
    }
    let change = before.map(|b| Change::between(&b, &records));
    if let Some(c) = &change {
        say(&c.table());
    }
    if opts.json {
        let models: Vec<Value> = tallies.iter().map(Tally::json).collect();
        let mut v = json!({"type": "eval", "models": models, "cases": records});
        if let Some(c) = change {
            v["against"] = c.json();
        }
        if let Some((_, left)) = &stopped {
            v["not_run"] = json!(left);
        }
        crate::json_out::put_line(out, &v);
    }
    Ok(u8::from(
        stopped.is_some() || !tallies.iter().any(|t| t.passed == t.cases),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(reply: &str, tools: &[&str], errors: u32) -> Observed {
        Observed {
            reply: reply.into(),
            tools: tools.iter().map(|s| s.to_string()).collect(),
            tool_errors: errors,
            calls: Vec::new(),
        }
    }

    #[test]
    fn every_expectation_is_checked() {
        let e = Expect {
            contains: vec!["Paris".into()],
            not_contains: vec!["Lyon".into()],
            matches: Some("^The".into()),
            tools_called: vec!["read_file".into()],
            tools_not_called: vec!["terminal".into()],
            max_tool_calls: Some(1),
            no_tool_errors: true,
            ..Default::default()
        };
        assert!(check(&e, &obs("The answer is Paris", &["read_file"], 0)).is_empty());
        let f = check(&e, &obs("Answer: Lyon", &["terminal", "read_file"], 1));
        assert_eq!(f.len(), 6, "{f:?}");
    }

    #[test]
    fn ignore_case_applies_to_contains_only() {
        let e = Expect {
            contains: vec!["PARIS".into()],
            matches: Some("paris".into()),
            ignore_case: true,
            ..Default::default()
        };
        let f = check(&e, &obs("Paris", &[], 0));
        // `contains` ignores the case, `matches` is a regex of its own (use (?i)).
        assert_eq!(f.len(), 1, "{f:?}");
    }

    #[test]
    fn the_cheapest_model_that_passes_everything_is_named() {
        let t = |model: &str, passed, ms, usd| Tally {
            passed,
            cases: 3,
            ms,
            usd,
            ..Tally::new(model)
        };
        let dear = t("dear", 3, 100, Some(0.4));
        let cheap = t("cheap", 3, 900, Some(0.1));
        let wrong = t("wrong", 2, 50, Some(0.0));
        let all = [dear.clone(), cheap.clone(), wrong.clone()];
        assert_eq!(choice(&all), "Cheapest that passes every case: cheap.");
        // Without every price, only the time can be compared.
        let free = t("free", 3, 80, None);
        let all = [dear, cheap, free];
        assert_eq!(choice(&all), "Fastest that passes every case: free.");
        assert_eq!(
            choice(&[wrong, t("none", 0, 1, None)]),
            "No model passes every case; closest: wrong."
        );
        assert_eq!(
            choice(&[t("none", 0, 1, None)]),
            "No model passes any case."
        );
        assert_eq!(cost(Some(0.00001)), "< $0.0001");
        assert_eq!(
            (cost(Some(0.0)), cost(None)),
            ("$0.0000".into(), "-".into())
        );
        assert_eq!(
            (seconds(420), seconds(12_600)),
            ("0.4 s".into(), "13 s".into())
        );
    }

    #[test]
    fn a_run_is_compared_with_an_earlier_one() {
        let case = |name: &str, passed: bool, input: u64, cached: u64, usd: f64| {
            json!({"name": name, "passed": passed, "duration_ms": 2000, "input_tokens": input,
                   "cached_tokens": cached, "output_tokens": 100, "cost_usd": usd})
        };
        let before = [
            case("a", true, 40_000, 0, 0.2),
            case("b", true, 10_000, 0, 0.05),
            case("gone", true, 9, 0, 9.0),
        ];
        let now = [
            case("a", true, 20_000, 15_000, 0.1),
            case("b", false, 5_000, 2_500, 0.025),
        ];
        let c = Change::between(&before, &now);
        assert_eq!((c.cases, c.alone), (2, 1));
        assert_eq!(
            c.table(),
            "\n            before     now        change\n\
             passed      2/2        1/2\n\
             tokens in   50.0k      25.0k      -50%\n\
             from cache  0%         70%\n\
             tokens out  200        200        +0%\n\
             cost        $0.2500    $0.1250    -50%\n\
             time        4.0 s      4.0 s      +0%\n\
             no longer passes: b\n\
             1 case(s) of only one of the two runs left out\n"
        );
        // What an earlier version did not measure is not invented.
        let old = json!({"name": "a", "passed": true, "duration_ms": 1000, "cost_usd": null});
        let t = Change::between(&[old], &now).table();
        assert!(
            t.contains("tokens in   -          20.0k\n") && t.contains("cost        -"),
            "{t}"
        );
        assert!(Change::between(&[], &now)
            .table()
            .contains("Nothing to compare"));
        assert_eq!(
            [tokens(850), tokens(41_200), tokens(1_300_000)],
            ["850", "41.2k", "1.30M"]
        );
    }

    #[test]
    fn a_file_is_validated() {
        let ready = parse(include_str!("../../../../docs/examples/eval-tokens.yaml")).unwrap();
        assert_eq!(ready.cases.len(), 5);
        assert_eq!(ready.cases[0].then.len(), 2);
        assert!(parse("cases:\n  - {name: a, message: hi}\n").is_ok());
        assert!(parse("cases: []\n").is_err());
        assert!(parse("cases:\n  - {name: a, message: hi}\n  - {name: a, message: yo}\n").is_err());
        assert!(parse("cases:\n  - {name: a, message: hi, expect: {matches: '('}}\n").is_err());
        assert!(parse("cases:\n  - {name: a, message: hi, nope: 1}\n").is_err());
        assert!(parse("cases:\n  - {name: '', message: hi}\n").is_err());
    }
}
