//! Les niveaux d'effort des modèles d'un harnais, lus dans ce que son programme publie, sans appel à un modèle ni
//! compte : la réponse d'initialisation de Claude Code, `codex debug models`, `opencode models --verbose`. Ils sont
//! lus une fois, puis gardés. Copilot ne dit rien : ses niveaux viennent de la table intégrée. Kimi n'a pas de niveaux.
//! Un modèle dont on ne sait rien ne reçoit aucun effort.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use neo_core::llm::{table_levels, wire_effort_with, EffortScale, Levels, EFFORT_LADDER};
use neo_store::config::{
    ProviderEntry, PROVIDER_KIND_ENGINE_CLAUDE, PROVIDER_KIND_ENGINE_CODEX,
    PROVIDER_KIND_ENGINE_COPILOT, PROVIDER_KIND_ENGINE_OPENCODE,
};
use serde_json::Value;

use super::run::ask;
use super::EngineRequest;

const TTL: Duration = Duration::from_secs(6 * 3600);
const RETRY: Duration = Duration::from_secs(300);
/// Un petit serveur met plusieurs secondes à démarrer Node.
const WITHIN: Duration = Duration::from_secs(20);
const OUTPUT_MAX: usize = 16 * 1024 * 1024;

const CLAUDE: [&str; 6] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
];
const INITIALIZE: &str =
    "{\"type\":\"control_request\",\"request_id\":\"levels\",\"request\":{\"subtype\":\"initialize\"}}\n";

type Models = BTreeMap<String, Vec<String>>;
/// Les niveaux par modèle : `None` pour un harnais qui n'a pas répondu, ou trop ancien pour les dire.
type Catalog = Option<Models>;
type Cell = Arc<tokio::sync::Mutex<Option<(Instant, Catalog)>>>;

/// Une case par provider et par configuration : un autre programme ou un autre compte relit ses modèles.
fn cell(req: &EngineRequest<'_>) -> Cell {
    static CELLS: OnceLock<Mutex<BTreeMap<String, Cell>>> = OnceLock::new();
    let key = format!(
        "{}\n{}\n{:?}\n{}",
        req.home.display(),
        req.provider_name,
        req.provider,
        req.sandbox.is_some()
    );
    let mut all = CELLS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    all.entry(key).or_default().clone()
}

/// Ceux de `found` que Neo sait nommer, du plus bas au plus haut. Codex a en plus des modes (`ultra`, `persistent`)
/// qui changent sa façon de travailler, pas seulement l'effort.
fn known<'a>(found: impl Iterator<Item = &'a str>) -> Vec<String> {
    let found: Vec<&str> = found.collect();
    EFFORT_LADDER
        .into_iter()
        .filter(|l| found.contains(l))
        .map(str::to_owned)
        .collect()
}

/// Les modèles de la réponse d'initialisation de Claude Code, par nom court (`opus`) et par identifiant complet.
/// `None` : une autre ligne, ou une version qui ne dit rien de l'effort.
fn claude(line: &str) -> Catalog {
    let v: Value = serde_json::from_str(line).ok()?;
    if v["type"] != "control_response" {
        return None;
    }
    let mut out = Models::new();
    let mut says = false;
    for m in v
        .pointer("/response/response/models")
        .and_then(Value::as_array)?
    {
        says |= m.get("supportsEffort").is_some();
        let found = m["supportedEffortLevels"].as_array().into_iter().flatten();
        let levels = known(found.filter_map(Value::as_str));
        for key in ["resolvedModel", "value"] {
            if let Some(name) = m[key].as_str() {
                out.insert(name.to_owned(), levels.clone());
            }
        }
    }
    says.then_some(out)
}

/// Le catalogue de `codex debug models`. Le modèle par défaut dépend du compte : il n'y est pas nommé.
fn codex(text: &str) -> Catalog {
    let v: Value = serde_json::from_str(text).ok()?;
    let mut out = Models::new();
    for m in v["models"].as_array()? {
        let Some(found) = m["supported_reasoning_levels"].as_array() else {
            continue;
        };
        if let Some(name) = m["slug"].as_str() {
            let levels = known(found.iter().filter_map(|l| l["effort"].as_str()));
            out.insert(name.to_owned(), levels);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// La sortie de `opencode models --verbose` : le nom de chaque modèle sur une ligne, puis sa fiche en JSON. Ses
/// variantes portent le nom de l'effort ; un modèle sans aucune n'a rien à régler.
fn opencode(text: &str) -> Catalog {
    let mut out = Models::new();
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        let mut fiches = serde_json::Deserializer::from_str(&rest[at..]).into_iter::<Value>();
        let Some(Ok(m)) = fiches.next() else { break };
        rest = &rest[at + fiches.byte_offset()..];
        let (Some(by), Some(id)) = (m["providerID"].as_str(), m["id"].as_str()) else {
            continue;
        };
        if let Some(v) = m["variants"].as_object() {
            out.insert(format!("{by}/{id}"), known(v.keys().map(String::as_str)));
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Lance le harnais et lit son catalogue.
async fn read(req: &EngineRequest<'_>) -> Catalog {
    // Toute la sortie, puis `parse` : le catalogue tient sur une ou plusieurs lignes.
    let mut all = String::new();
    let mut whole = |line: Option<&str>, parse: fn(&str) -> Catalog| match line {
        Some(l) if all.len() + l.len() <= OUTPUT_MAX => {
            all.push_str(l);
            all.push('\n');
            None
        }
        Some(_) => None,
        None => parse(&all),
    };
    match req.provider.kind.as_str() {
        PROVIDER_KIND_ENGINE_CLAUDE => {
            ask(req, &CLAUDE, Some(INITIALIZE), WITHIN, |l| claude(l?)).await
        }
        PROVIDER_KIND_ENGINE_CODEX => {
            ask(req, &["debug", "models"], None, WITHIN, |l| whole(l, codex)).await
        }
        PROVIDER_KIND_ENGINE_OPENCODE => {
            let args = ["models", "--verbose"];
            ask(req, &args, None, WITHIN, |l| whole(l, opencode)).await
        }
        _ => None,
    }
}

async fn catalog(req: &EngineRequest<'_>) -> Catalog {
    let cell = cell(req);
    let mut kept = cell.lock().await;
    if let Some((until, c)) = kept.as_ref() {
        if *until > Instant::now() {
            return c.clone();
        }
    }
    let last = kept.take().and_then(|(_, c)| c);
    if last.is_some() && super::run::slot().available_permits() == 0 {
        // Un tour occupe le harnais, parfois longtemps : la dernière lecture suffit.
        *kept = Some((Instant::now() + RETRY, last.clone()));
        return last;
    }
    let found = read(req).await;
    let ttl = if found.is_some() { TTL } else { RETRY };
    let now = found.or(last);
    *kept = Some((Instant::now() + ttl, now.clone()));
    now
}

fn levels_of(catalog: &Models, model: &str) -> Option<Vec<String>> {
    let name = if model.is_empty() { "default" } else { model };
    // `opus[1m]` est `opus` avec une autre fenêtre de contexte.
    catalog
        .get(name)
        .or_else(|| catalog.get(name.split_once('[')?.0))
        .cloned()
}

/// Les niveaux du modèle de `req` ; `None` : inconnus.
async fn levels(req: &EngineRequest<'_>) -> Option<Vec<String>> {
    let table = |service: &str| match table_levels(service, req.model) {
        Levels::Known(l) => Some(l),
        _ => None,
    };
    let own = |c: Models| levels_of(&c, req.model);
    // Un modèle que le harnais accepte sans le lister (une version précédente) est cherché dans la table. Codex
    // connaît le réglage depuis toujours : la table suffit si son catalogue, trop long pour le démon, n'arrive pas.
    match req.provider.kind.as_str() {
        PROVIDER_KIND_ENGINE_COPILOT => table("github-copilot"),
        PROVIDER_KIND_ENGINE_CODEX => {
            let listed = catalog(req).await.and_then(own);
            listed.or_else(|| table("api.openai.com"))
        }
        PROVIDER_KIND_ENGINE_CLAUDE => {
            own(catalog(req).await?).or_else(|| table("api.anthropic.com"))
        }
        _ => own(catalog(req).await?),
    }
}

/// Ce que l'écran propose pour un modèle de harnais ; `auto` est vide : sans choix, le harnais garde le sien.
/// La lecture continue si l'écran n'attend pas : la réponse sert à la demande suivante.
pub async fn scale(
    home: std::path::PathBuf,
    provider_name: String,
    provider: ProviderEntry,
    model: String,
    sandbox: Option<std::path::PathBuf>,
) -> EffortScale {
    let read = tokio::spawn(async move {
        let req = EngineRequest {
            provider_name: &provider_name,
            provider: &provider,
            model: &model,
            effort: None,
            prompt: "",
            session: "effort-levels",
            home: &home,
            cwd: None,
            sandbox: sandbox
                .as_deref()
                .map(|socket| super::EngineSandbox { socket, roots: &[] }),
        };
        levels(&req).await
    });
    EffortScale {
        levels: read.await.ok().flatten(),
        auto: None,
    }
}

/// L'effort à transmettre au harnais pour le niveau choisi par la personne : le plus proche de ceux du modèle.
/// `None` : rien (modèle sans effort, ou dont on ne sait rien).
pub(super) async fn argument(req: &EngineRequest<'_>, chosen: &str) -> Option<String> {
    let levels = levels(req).await.filter(|l| !l.is_empty())?;
    wire_effort_with(chosen, Some(&levels))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"{"type":"control_response","response":{"subtype":"success","request_id":"levels","response":{"commands":[],"models":[
        {"value":"default","resolvedModel":"claude-s","supportsEffort":true,"supportedEffortLevels":["low","high","max"]},
        {"value":"opus","resolvedModel":"claude-o","supportsEffort":true,"supportedEffortLevels":["low","medium","high","xhigh","max"]},
        {"value":"haiku","resolvedModel":"claude-h"}]}}}"#;

    #[test]
    fn the_answer_of_claude_code_gives_the_levels_of_each_model() {
        let c = claude(LINE).unwrap();
        assert_eq!(levels_of(&c, "opus").unwrap().len(), 5);
        assert_eq!(levels_of(&c, "opus[1m]"), levels_of(&c, "claude-o"));
        assert_eq!(levels_of(&c, "").unwrap(), ["low", "high", "max"]);
        assert!(levels_of(&c, "haiku").unwrap().is_empty());
        assert!(levels_of(&c, "claude-other").is_none());
    }

    #[test]
    fn a_version_silent_about_effort_gives_nothing() {
        assert!(claude(r#"{"type":"system","subtype":"init"}"#).is_none());
        let old =
            r#"{"type":"control_response","response":{"response":{"models":[{"value":"opus"}]}}}"#;
        assert!(claude(old).is_none());
        assert!(claude("not json").is_none());
    }

    #[test]
    fn codex_lists_the_levels_of_its_models() {
        let c = codex(
            r#"{"models":[
            {"slug":"gpt-a","supported_reasoning_levels":[{"effort":"max"},{"effort":"low"},{"effort":"ultra"}]},
            {"slug":"gpt-b","supported_reasoning_levels":[]},{"slug":"gpt-c"}]}"#,
        )
        .unwrap();
        assert_eq!(levels_of(&c, "gpt-a").unwrap(), ["low", "max"]);
        assert!(levels_of(&c, "gpt-b").unwrap().is_empty());
        assert!(levels_of(&c, "gpt-c").is_none());
        assert!(levels_of(&c, "").is_none());
        assert!(codex("error: unrecognized subcommand").is_none());
    }

    #[test]
    fn opencode_lists_the_variants_of_its_models() {
        let text = "opencode/a\n{\n \"id\": \"a\",\n \"providerID\": \"opencode\",\n \"variants\": {\"high\": {}, \"low\": {}, \"fast\": {}}\n}\nopenai/b\n{\n \"id\": \"b\", \"providerID\": \"openai\", \"variants\": {}\n}\n";
        let c = opencode(text).unwrap();
        assert_eq!(levels_of(&c, "opencode/a").unwrap(), ["low", "high"]);
        assert!(levels_of(&c, "openai/b").unwrap().is_empty());
        assert!(opencode("usage: opencode").is_none());
    }
}
