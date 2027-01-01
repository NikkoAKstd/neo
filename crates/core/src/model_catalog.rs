//! Le catalogue des modèles téléchargé à la demande (`neo models update`, ou Réglages › Modèles) : ce que
//! models.dev (données ouvertes, licence MIT) dit des modèles sortis après cette version de Neo.
//!
//! Il passe DEVANT les tables intégrées (`effort_table`, `vision_table`, `price_table`, `model_table`) et derrière
//! `config.yaml`. Sans fichier, rien ne change. Neo ne le télécharge jamais de lui-même : il faut une commande ou un
//! clic. Le fichier vit dans le dossier de données ; un serveur en marche relit celui que la CLI vient d'écrire.

use std::collections::{btree_map::Entry, BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::llm::{undated, Levels};
use crate::model_meta::Price;

/// Le fichier du catalogue, dans le dossier de données.
pub const CATALOG_FILE: &str = "model_catalog.json";
/// Ce qui est téléchargé.
pub const CATALOG_URL: &str = "https://models.dev/api.json";
const MAX_DOWNLOAD: usize = 48 * 1024 * 1024;
const MAX_FILE: u64 = 16 * 1024 * 1024;
const RECHECK: Duration = Duration::from_secs(20);
/// En dessous, ce n'est pas le catalogue (page d'erreur, format changé) : l'ancien reste.
const MIN_MODELS: usize = 50;

const LADDER: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
/// Les éditeurs qui servent leurs propres modèles : leur parole l'emporte (comme `gen_efforts.py`).
const MAKERS: [&str; 16] = [
    "openai",
    "anthropic",
    "google",
    "deepseek",
    "alibaba",
    "xai",
    "mistral",
    "moonshotai",
    "zai",
    "minimax",
    "cohere",
    "xiaomi",
    "stepfun",
    "tencent-tokenhub",
    "nvidia",
    "perplexity",
];
/// L'adresse des services dont models.dev ne la donne pas.
const HOSTS: [(&str, &str); 12] = [
    ("openai", "api.openai.com"),
    ("anthropic", "api.anthropic.com"),
    ("google", "generativelanguage.googleapis.com"),
    ("xai", "api.x.ai"),
    ("mistral", "api.mistral.ai"),
    ("groq", "api.groq.com"),
    ("cerebras", "api.cerebras.ai"),
    ("togetherai", "api.together.xyz"),
    ("deepinfra", "api.deepinfra.com"),
    ("cohere", "api.cohere.com"),
    ("perplexity", "api.perplexity.ai"),
    ("github-copilot", "github-copilot"),
];
/// Revend presque tout : sa parole vient après celle de l'éditeur.
const RESELLER: &str = "openrouter";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelCatalog {
    /// Secondes Unix de la lecture.
    pub fetched_at: i64,
    /// Nombre de modèles décrits.
    pub models: usize,
    /// Niveaux d'effort (séparés par des espaces) par modèle, sans organisation.
    efforts: BTreeMap<String, String>,
    /// Les exceptions d'un service, par nom d'hôte ; vide : inconnus chez lui.
    hosts: BTreeMap<String, BTreeMap<String, String>>,
    /// Lit les images ou non ; absent quand les services se contredisent.
    vision: BTreeMap<String, bool>,
    /// Dollars par million de tokens (entrée, sortie).
    prices: BTreeMap<String, (f64, f64)>,
    /// Dollars par million de tokens relus du cache, quand ils sont publiés.
    cache_reads: BTreeMap<String, f64>,
    contexts: BTreeMap<String, u64>,
}

fn valid_id(id: &str) -> bool {
    id.len() <= 128
        && id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._:@/+-".contains(&b))
}

fn bare(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or_default()
}

/// Points et tirets se valent (`claude-opus-4.5`, `claude-opus-4-5`).
fn dashed(id: &str) -> String {
    id.replace('.', "-")
}

fn levels_of(model: &Value) -> String {
    let options = model["reasoning_options"].as_array();
    let Some(o) = options
        .into_iter()
        .flatten()
        .find(|o| o["type"] == "effort")
    else {
        return String::new();
    };
    let has = |l: &str| {
        o["values"]
            .as_array()
            .is_some_and(|v| v.iter().any(|x| x == l))
    };
    let kept: Vec<&str> = LADDER.into_iter().filter(|l| has(l)).collect();
    kept.join(" ")
}

fn host_of(name: &str, provider: &Value) -> Option<String> {
    if let Some((_, h)) = HOSTS.iter().find(|(n, _)| *n == name) {
        return Some((*h).to_owned());
    }
    let url = reqwest::Url::parse(provider["api"].as_str()?).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    let local = host == "localhost" || host == "127.0.0.1";
    (!local && !host.contains(['$', '{', '%'])).then_some(host)
}

impl ModelCatalog {
    /// Lit le document de models.dev. Refuse ce qui n'en a pas la forme.
    pub fn build(doc: &Value, fetched_at: i64) -> Result<ModelCatalog, String> {
        let strange = || "this is not the models.dev catalog".to_owned();
        let providers = doc.as_object().ok_or_else(strange)?;
        // Les éditeurs d'abord : le premier qui parle d'un modèle a raison.
        let rank = |n: &str| match MAKERS.iter().position(|m| *m == n) {
            Some(i) => i,
            None if n == RESELLER => MAKERS.len(),
            None => MAKERS.len() + 1,
        };
        let mut order: Vec<(&String, &Value)> = providers.iter().collect();
        order.sort_by_key(|(n, _)| (rank(n), n.as_str()));

        let mut out = ModelCatalog {
            fetched_at,
            ..Default::default()
        };
        let mut votes: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
        let mut eyes: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        let mut made: BTreeMap<String, bool> = BTreeMap::new();
        let mut served: Vec<(String, BTreeMap<String, String>)> = Vec::new();
        let mut known = BTreeSet::new();
        for (name, p) in &order {
            let Some(models) = p["models"].as_object() else {
                continue;
            };
            let (maker, reseller) = (rank(name) < MAKERS.len(), name.as_str() == RESELLER);
            let mut rows = BTreeMap::new();
            for (id, m) in models {
                let id = id.to_lowercase();
                if !valid_id(&id) {
                    continue;
                }
                let key = bare(&id).to_owned();
                known.insert(key.clone());
                let levels = levels_of(m);
                // OpenRouter publie ses niveaux, lus en direct.
                if !reseller {
                    if !levels.is_empty() {
                        if maker {
                            out.efforts
                                .entry(key.clone())
                                .or_insert_with(|| levels.clone());
                        }
                        *votes
                            .entry(key.clone())
                            .or_default()
                            .entry(levels.clone())
                            .or_default() += 1;
                    }
                    rows.insert(id.clone(), levels);
                }
                if let Some(input) = m.pointer("/modalities/input").and_then(Value::as_array) {
                    if m["tool_call"] == true {
                        let sees = input.iter().any(|x| x == "image");
                        let e = eyes.entry(key.clone()).or_default();
                        if sees {
                            e.0 += 1;
                        } else {
                            e.1 += 1;
                        }
                        if maker {
                            made.entry(key.clone()).or_insert(sees);
                        }
                    }
                }
                if maker || reseller {
                    let cost = |k: &str| m["cost"][k].as_f64().filter(|c| *c > 0.0 && *c < 1e5);
                    if let (Some(i), Some(o)) = (cost("input"), cost("output")) {
                        if !key.contains(':') {
                            // Les deux du même service : un rabais ne vaut que chez qui l'accorde.
                            if let Entry::Vacant(e) = out.prices.entry(dashed(&key)) {
                                e.insert((i, o));
                                if let Some(c) = cost("cache_read").filter(|c| *c <= i) {
                                    out.cache_reads.insert(dashed(&key), c);
                                }
                            }
                        }
                    }
                    let window = m.pointer("/limit/context").and_then(Value::as_u64);
                    if let Some(w) =
                        window.filter(|w| crate::model_meta::CONTEXT_WINDOW_RANGE.contains(w))
                    {
                        out.contexts.entry(dashed(&key)).or_insert(w);
                    }
                }
            }
            if let Some(host) = host_of(name, p).filter(|_| !reseller) {
                served.push((host, rows));
            }
        }
        if known.len() < MIN_MODELS {
            return Err(strange());
        }
        out.models = known.len();
        for (model, v) in votes {
            // La majorité ; à égalité, le premier par ordre alphabétique (stable d'une lecture à l'autre).
            let best = v
                .into_iter()
                .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)));
            if let Some((levels, _)) = best {
                out.efforts.entry(model).or_insert(levels);
            }
        }
        for (model, (yes, no)) in eyes {
            // Dire à tort « aveugle » prive de l'outil : l'éditeur, ou deux services et aucun avis contraire.
            let seen = match made.get(&model) {
                Some(s) => Some(*s),
                None if yes > 0 => Some(true),
                None if no >= 2 => Some(false),
                None => None,
            };
            if let Some(s) = seen {
                out.vision.insert(model, s);
            }
        }
        let mut hosts: BTreeMap<String, BTreeMap<String, Option<String>>> = BTreeMap::new();
        for (host, rows) in served {
            let h = hosts.entry(host).or_default();
            for (id, levels) in rows {
                // Deux offres d'un même hôte qui se contredisent : la table générale décide.
                h.entry(id)
                    .and_modify(|l| {
                        if l.as_ref() != Some(&levels) {
                            *l = None;
                        }
                    })
                    .or_insert(Some(levels));
            }
        }
        for (host, rows) in hosts {
            let general = |id: &str| out.efforts.get(bare(id)).map_or("", String::as_str);
            let differs: BTreeMap<String, String> = rows
                .into_iter()
                .filter_map(|(id, l)| Some((id, l?)))
                .filter(|(id, l)| general(id) != l)
                .collect();
            if !differs.is_empty() {
                out.hosts.insert(host, differs);
            }
        }
        Ok(out)
    }

    /// Les niveaux de `model` chez `host` ; `None` : ce catalogue ne connaît pas le modèle.
    pub(crate) fn levels(&self, host: &str, model: &str) -> Option<Levels> {
        let own = self.hosts.get(host);
        let look = |id: &str| {
            own.and_then(|t| t.get(id))
                .or_else(|| self.efforts.get(bare(id)))
        };
        let found = look(model).or_else(|| look(undated(model)?))?;
        Some(match found.as_str() {
            "" => Levels::Unknown,
            l => Levels::Known(l.split(' ').map(str::to_owned).collect()),
        })
    }

    /// Si `model` (sans organisation) lit les images ; `None` : inconnu ici.
    pub(crate) fn sees(&self, model: &str) -> Option<bool> {
        let look = |id: &str| self.vision.get(id).copied();
        look(model).or_else(|| look(undated(model)?))
    }

    pub(crate) fn price(&self, model: &str) -> Option<Price> {
        let look = |id: &str| {
            let id = dashed(id);
            self.prices.get(&id).map(|(input, output)| Price {
                input: *input,
                output: *output,
                cache_read: self.cache_reads.get(&id).copied(),
            })
        };
        look(bare(model)).or_else(|| look(undated(bare(model))?))
    }

    pub(crate) fn context(&self, model: &str) -> Option<u64> {
        let look = |id: &str| self.contexts.get(&dashed(id)).copied();
        look(bare(model)).or_else(|| look(undated(bare(model))?))
    }

    /// Écrit le catalogue dans `home` et le met en service dans ce programme.
    pub fn save(self, home: &Path) -> Result<Arc<ModelCatalog>, String> {
        let text = serde_json::to_vec(&self).map_err(|e| e.to_string())?;
        let path = home.join(CATALOG_FILE);
        let temp = home.join(format!(".{CATALOG_FILE}.{}", std::process::id()));
        std::fs::write(&temp, text)
            .and_then(|()| std::fs::rename(&temp, &path))
            .map_err(|e| {
                let _ = std::fs::remove_file(&temp);
                format!("cannot write {}: {e}", path.display())
            })?;
        let kept = Arc::new(self);
        if let Ok(mut s) = shelf().lock() {
            if s.home.as_deref() == Some(home) {
                s.stamp = stamp(&path);
                s.checked = Some(Instant::now());
                s.catalog = Some(kept.clone());
            }
        }
        Ok(kept)
    }
}

/// Télécharge et lit le catalogue.
pub async fn download(url: &str, now: i64) -> Result<ModelCatalog, String> {
    let client = crate::outbound::client_builder()
        .timeout(Duration::from_secs(90))
        .user_agent(concat!("neo/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let unreachable = |_| "models.dev cannot be reached".to_owned();
    let mut resp = client.get(url).send().await.map_err(unreachable)?;
    if !resp.status().is_success() {
        return Err(format!("models.dev answered {}", resp.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(unreachable)? {
        if body.len() + chunk.len() > MAX_DOWNLOAD {
            return Err("the models.dev catalog is too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    read(&body, now)
}

/// Le catalogue d'un fichier `api.json` déjà téléchargé (serveur sans accès à Internet).
pub fn read(body: &[u8], now: i64) -> Result<ModelCatalog, String> {
    let doc: Value =
        serde_json::from_slice(body).map_err(|_| "this is not a JSON document".to_owned())?;
    ModelCatalog::build(&doc, now)
}

/// Le catalogue en service, et le fichier d'où il vient.
#[derive(Default)]
struct Shelf {
    home: Option<PathBuf>,
    stamp: Option<(SystemTime, u64)>,
    checked: Option<Instant>,
    catalog: Option<Arc<ModelCatalog>>,
}

fn shelf() -> &'static Mutex<Shelf> {
    static S: OnceLock<Mutex<Shelf>> = OnceLock::new();
    S.get_or_init(Mutex::default)
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Le dossier où ce programme lit le catalogue.
pub fn use_home(home: &Path) {
    if let Ok(mut s) = shelf().lock() {
        *s = Shelf {
            home: Some(home.to_path_buf()),
            ..Default::default()
        };
    }
}

/// Le catalogue en service ; relit le fichier quand il a changé (`neo models update` à côté d'un serveur).
pub fn current() -> Option<Arc<ModelCatalog>> {
    let mut s = shelf().lock().ok()?;
    let path = s.home.as_ref()?.join(CATALOG_FILE);
    if s.checked.is_none_or(|t| t.elapsed() >= RECHECK) {
        s.checked = Some(Instant::now());
        let seen = stamp(&path);
        if seen != s.stamp {
            s.stamp = seen;
            // Un fichier illisible ou d'un autre format : les tables intégrées.
            s.catalog = seen
                .filter(|(_, len)| *len <= MAX_FILE)
                .and_then(|_| std::fs::read(&path).ok())
                .and_then(|b| serde_json::from_slice(&b).ok())
                .map(Arc::new);
        }
    }
    s.catalog.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Un petit models.dev : deux éditeurs, un revendeur, un service, et de quoi atteindre le minimum.
    fn doc() -> Value {
        let model = |efforts: &[&str], inputs: &[&str], ctx: u64, cost: (f64, f64)| {
            json!({
                "tool_call": true,
                "reasoning_options": [{"type": "effort", "values": efforts}],
                "modalities": {"input": inputs},
                "limit": {"context": ctx},
                "cost": {"input": cost.0, "output": cost.1},
            })
        };
        let mut many = serde_json::Map::new();
        for i in 0..60 {
            many.insert(format!("filler-{i}"), json!({"tool_call": true}));
        }
        let mut doc = json!({
            "openai": {"models": {
                "gpt-9": model(&["low", "medium", "high", "max"], &["text", "image"], 900_000, (3.0, 12.0)),
                "GPT-9-Mini": model(&["high", "low"], &["text"], 400_000, (0.5, 2.0)),
            }},
            "openrouter": {"models": {
                "openai/gpt-9": model(&["none"], &["text"], 1_000, (9.0, 90.0)),
                "acme/road-2.5": model(&["none"], &["text"], 64_000, (0.1, 0.4)),
                "acme/road-2.5:free": model(&[], &["text"], 64_000, (0.0, 0.0)),
            }},
            "relay": {"api": "https://relay.example.com/v1", "models": {
                "openai/gpt-9": model(&["low"], &["text"], 32_000, (1.0, 1.0)),
                "road-2.5": model(&["low", "high"], &["text"], 32_000, (1.0, 1.0)),
            }},
            "local": {"api": "http://127.0.0.1:1234/v1", "models": {"road-2.5": model(&["low", "high"], &["text"], 1, (0.0, 0.0))}},
            "bulk": {"models": Value::Object(many)},
        });
        // Only the maker's discount counts for its price, and a discount is never above the price.
        doc["openai"]["models"]["gpt-9"]["cost"]["cache_read"] = json!(0.3);
        doc["openrouter"]["models"]["acme/road-2.5"]["cost"]["cache_read"] = json!(0.2);
        doc
    }

    fn known(l: &str) -> Option<Levels> {
        Some(Levels::Known(l.split(' ').map(str::to_owned).collect()))
    }

    #[test]
    fn the_maker_is_believed_first() {
        let c = ModelCatalog::build(&doc(), 7).unwrap();
        assert_eq!(c.fetched_at, 7);
        assert!(c.models > MIN_MODELS);
        assert_eq!(
            c.levels("api.openai.com", "gpt-9"),
            known("low medium high max")
        );
        // Un service qui en accepte moins le dit pour lui seul.
        assert_eq!(c.levels("relay.example.com", "openai/gpt-9"), known("low"));
        assert_eq!(
            c.levels("elsewhere.example", "openai/gpt-9-2027-01-31"),
            known("low medium high max")
        );
        assert_eq!(c.levels("x", "road-2.5"), known("low high"));
        assert_eq!(c.levels("x", "nobody"), None);
        assert_eq!(c.sees("gpt-9"), Some(true));
        assert_eq!(c.sees("gpt-9-mini"), Some(false));
        assert_eq!(c.sees("road-2.5"), Some(false));
        assert_eq!(c.sees("nobody"), None);
        let price = |input, output, cache_read| Price {
            input,
            output,
            cache_read,
        };
        assert_eq!(c.price("openai/gpt-9"), Some(price(3.0, 12.0, Some(0.3))));
        assert_eq!(c.price("acme/road-2-5"), Some(price(0.1, 0.4, None)));
        assert_eq!(c.context("gpt-9"), Some(900_000));
        assert_eq!(c.context("road-2.5"), Some(64_000));
    }

    #[test]
    fn something_else_is_refused() {
        assert!(ModelCatalog::build(&json!([]), 0).is_err());
        assert!(ModelCatalog::build(&json!({"error": "nope"}), 0).is_err());
        assert!(read(b"<html>", 0).is_err());
    }

    #[test]
    fn a_saved_catalog_is_read_back() {
        let home = tempfile::tempdir().unwrap();
        let c = ModelCatalog::build(&doc(), 7).unwrap();
        c.clone().save(home.path()).unwrap();
        let text = std::fs::read(home.path().join(CATALOG_FILE)).unwrap();
        assert_eq!(serde_json::from_slice::<ModelCatalog>(&text).unwrap(), c);
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 1);
    }
}
