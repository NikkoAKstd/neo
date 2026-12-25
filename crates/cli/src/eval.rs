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

use std::sync::Arc;

use neo_core::AgentEvent;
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
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub name: String,
    pub message: String,
    pub model: Option<String>,
    #[serde(default)]
    pub expect: Expect,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct EvalFile {
    pub model: Option<String>,
    /// Les modèles à comparer (`-m a,b` les remplace).
    pub models: Vec<String>,
    pub profile: Option<String>,
    pub cases: Vec<Case>,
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
    Ok(f)
}

/// Ce qu'un tour a produit, pour les vérifications.
#[derive(Debug, Default, Clone)]
pub struct Observed {
    pub reply: String,
    /// Les noms des outils appelés, dans l'ordre.
    pub tools: Vec<String>,
    pub tool_errors: u32,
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
}

/// Le nombre de modèles comparés en une fois.
const MAX_MODELS: usize = 8;

/// Un cas, joué une fois.
struct Played {
    failures: Vec<String>,
    observed: Observed,
    ms: u64,
    input: u64,
    output: u64,
    /// `None` : un modèle qui a servi n'a pas de prix connu.
    usd: Option<f64>,
    session: String,
}

/// Le total d'un modèle sur tous les cas.
#[derive(Debug, Default, Clone, PartialEq)]
struct Tally {
    model: String,
    passed: usize,
    cases: usize,
    ms: u64,
    input: u64,
    output: u64,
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
        self.input += p.input;
        self.output += p.output;
        self.usd = self.usd.zip(p.usd).map(|(a, b)| a + b);
    }

    fn json(&self) -> Value {
        json!({
            "model": self.model,
            "passed": self.passed,
            "failed": self.cases - self.passed,
            "average_ms": self.ms / self.cases.max(1) as u64,
            "input_tokens": self.input,
            "output_tokens": self.output,
            "cost_usd": self.usd,
        })
    }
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
            let r = chat
                .run_events(
                    &case.message,
                    CancellationToken::new(),
                    &mut |ev| match ev {
                        AgentEvent::MessageComplete { text, .. } => observed.reply = text,
                        AgentEvent::ToolComplete { name, error, .. } => {
                            observed.tools.push(name);
                            if error {
                                observed.tool_errors += 1;
                            }
                        }
                        _ => {}
                    },
                )
                .await;
            match r {
                Ok(Ok(neo_core::TurnOutcome::Completed { .. })) => {}
                Ok(Ok(_)) => problem = Some("the turn was interrupted".into()),
                Ok(Err(e)) => problem = Some(format!("the turn failed: {e}")),
                Err(e) => problem = Some(e.to_string()),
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
        failures,
        observed,
        ms,
        input: used.iter().map(|u| u.1).sum(),
        output: used.iter().map(|u| u.2).sum(),
        usd: used.iter().try_fold(0.0, |sum, (m, i, o, c)| {
            neo_store::ledger_usd(engine.config.model_price(m), *i, *o, *c).map(|v| sum + v)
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
    if models.len() > 1 {
        return compare(&file, &cases, &models, &opts, &engine, &term, &out).await;
    }
    let mut records: Vec<Value> = Vec::new();
    let mut total = Tally::new("");
    for case in cases {
        let model = models
            .first()
            .or(case.model.as_ref())
            .or(file.model.as_ref())
            .cloned();
        let p = play(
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
            let tag = if p.failures.is_empty() {
                "PASS"
            } else {
                "FAIL"
            };
            put(&out, &format!("{tag} {}\n", case.name));
            for f in &p.failures {
                put(&out, &format!("     - {f}\n"));
            }
        }
        records.push(record(case, None, &p, &opts));
    }
    if opts.json {
        crate::json_out::put_line(
            &out,
            &json!({"type": "eval", "passed": total.passed, "failed": total.cases - total.passed, "cost_usd": total.usd, "cases": records}),
        );
    } else {
        put(
            &out,
            &format!("\n{}/{} passed\n", total.passed, total.cases),
        );
    }
    Ok(u8::from(total.passed != total.cases))
}

fn record(case: &Case, model: Option<&str>, p: &Played, opts: &EvalOpts) -> Value {
    let mut v = json!({
        "name": case.name,
        "passed": p.failures.is_empty(),
        "failures": p.failures,
        "reply": p.observed.reply,
        "tools": p.observed.tools,
        "duration_ms": p.ms,
        "cost_usd": p.usd,
        "session_id": if opts.keep { json!(p.session) } else { Value::Null },
    });
    if let Some(m) = model {
        v["model"] = json!(m);
    }
    v
}

/// Les mêmes cas sur chaque modèle : une ligne par cas, une par modèle, et celui à choisir. Code 0 dès qu'un modèle
/// tient tous les cas.
async fn compare(
    file: &EvalFile,
    cases: &[&Case],
    models: &[String],
    opts: &EvalOpts,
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
    for case in cases {
        let mut cells = Vec::new();
        for (m, tally) in models.iter().zip(&mut tallies) {
            let p = play(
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
            let tag = if p.failures.is_empty() {
                "PASS"
            } else {
                "FAIL"
            };
            cells.push(format!("{tag} {}", seconds(p.ms)));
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
    let picked = choice(&tallies);
    let wide = longest(&mut models.iter().map(String::as_str));
    let widths = [6, 13, 9];
    let head = ["passed", "time per case", "total cost"].map(String::from);
    say(&format!("\n{}", row("model", wide, &head, &widths)));
    for t in &tallies {
        let cells = [
            format!("{}/{}", t.passed, t.cases),
            seconds(t.ms / t.cases.max(1) as u64),
            cost(t.usd),
        ];
        say(&row(&t.model, wide, &cells, &widths));
    }
    say(&format!("\n{picked}\n"));
    if opts.json {
        let models: Vec<Value> = tallies.iter().map(Tally::json).collect();
        crate::json_out::put_line(
            out,
            &json!({"type": "eval", "models": models, "cases": records}),
        );
    }
    Ok(u8::from(!tallies.iter().any(|t| t.passed == t.cases)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(reply: &str, tools: &[&str], errors: u32) -> Observed {
        Observed {
            reply: reply.into(),
            tools: tools.iter().map(|s| s.to_string()).collect(),
            tool_errors: errors,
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
    fn a_file_is_validated() {
        assert!(parse("cases:\n  - {name: a, message: hi}\n").is_ok());
        assert!(parse("cases: []\n").is_err());
        assert!(parse("cases:\n  - {name: a, message: hi}\n  - {name: a, message: yo}\n").is_err());
        assert!(parse("cases:\n  - {name: a, message: hi, expect: {matches: '('}}\n").is_err());
        assert!(parse("cases:\n  - {name: a, message: hi, nope: 1}\n").is_err());
        assert!(parse("cases:\n  - {name: '', message: hi}\n").is_err());
    }
}
