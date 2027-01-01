//! Classement des modèles par capacité : l'indice d'intelligence d'Artificial Analysis.
//!
//! Source en ligne : `GET https://artificialanalysis.ai/api/v2/language/models/free` (en-tête `x-api-key`,
//! 100 requêtes par 24 h au palier gratuit), lue au plus toutes les `model_ranking.refresh_hours` heures et
//! gardée dans `<home>/model_ranking.json` (elle survit au redémarrage et à une panne). Sans clé, ou si le
//! service ne répond pas, le classement retombe sur la table intégrée (`neo_core`, `score_table.rs`).
//! Un modèle absent des deux n'a pas de score : les listes le mettent en bas.

use neo_store::config::Config;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

const URL: &str = "https://artificialanalysis.ai/api/v2/language/models/free";
const FILE: &str = "model_ranking.json";
const MAX_PAGES: u32 = 10;

/// Les scores lus, par clé de classement (`neo_core::model_meta::ranking_key`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Snapshot {
    /// Secondes Unix de la lecture ; 0 : jamais lu.
    fetched_at: i64,
    scores: HashMap<String, f64>,
}

fn cache() -> &'static RwLock<Option<Arc<Snapshot>>> {
    static C: OnceLock<RwLock<Option<Arc<Snapshot>>>> = OnceLock::new();
    C.get_or_init(|| RwLock::new(None))
}

static INFLIGHT: AtomicBool = AtomicBool::new(false);
/// Secondes Unix du dernier essai, réussi ou non.
static LAST_TRY: AtomicI64 = AtomicI64::new(0);
const RETRY_S: i64 = 15 * 60;

pub(crate) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn snapshot(home: &Path) -> Arc<Snapshot> {
    if let Some(s) = cache().read().ok().and_then(|g| g.clone()) {
        return s;
    }
    let loaded: Snapshot = std::fs::read_to_string(home.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let s = Arc::new(loaded);
    if let Ok(mut g) = cache().write() {
        *g = Some(s.clone());
    }
    s
}

/// D'où vient le classement : `artificial_analysis` (lu en ligne, dernière lecture), ou `table` (repli).
pub fn source(home: &Path) -> (&'static str, i64) {
    let s = snapshot(home);
    if s.fetched_at > 0 && !s.scores.is_empty() {
        ("artificial_analysis", s.fetched_at)
    } else {
        ("table", 0)
    }
}

/// Le score (0..100) d'un modèle : Artificial Analysis d'abord, la table intégrée ensuite.
pub fn score(home: &Path, model: &str) -> Option<f64> {
    let s = snapshot(home);
    s.scores
        .get(&neo_core::model_meta::ranking_key(model))
        .copied()
        .or_else(|| neo_core::model_meta::score_lookup(model))
}

/// La clé réglée (variable d'environnement, `.env` ou coffre), s'il y en a une.
fn key(config: &Config, home: &Path) -> Option<String> {
    let name = config.model_ranking.api_key_env.trim();
    if name.is_empty() {
        return None;
    }
    neo_store::secrets::resolve_secret(home, name)
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty())
}

/// Lance en arrière-plan la relecture si une clé est réglée et que la dernière lecture est trop ancienne.
/// Sans effet (et sans réseau) sans clé ; une seule relecture à la fois. Après un échec, pas de nouvel essai
/// avant [`RETRY_S`] : une clé refusée n'épuise pas le quota à chaque ouverture d'une liste.
pub fn refresh_if_stale(config: &Config, home: &Path) {
    let t = now();
    if t - snapshot(home).fetched_at < i64::from(config.model_ranking.refresh_hours) * 3600
        || t - LAST_TRY.load(Ordering::SeqCst) < RETRY_S
    {
        return;
    }
    let Some(key) = key(config, home) else {
        return;
    };
    if INFLIGHT.swap(true, Ordering::SeqCst) {
        return;
    }
    let home = home.to_path_buf();
    tokio::spawn(async move {
        // Panne ou palier épuisé : le classement garde la dernière lecture, ou la table intégrée.
        let _ = read(&key, &home).await;
        INFLIGHT.store(false, Ordering::SeqCst);
    });
}

/// Lit le classement tout de suite (une clé vient d'être enregistrée) ; rend le nombre de noms classés, ou
/// pourquoi la lecture a échoué.
pub async fn refresh_now(config: &Config, home: &Path) -> Result<usize, String> {
    let key = key(config, home).ok_or("no API key is set for Artificial Analysis")?;
    read(&key, home).await
}

async fn read(key: &str, home: &Path) -> Result<usize, String> {
    LAST_TRY.store(now(), Ordering::SeqCst);
    let scores = fetch(key).await?;
    if scores.is_empty() {
        return Err("Artificial Analysis answered without any score".into());
    }
    let snap = Snapshot {
        fetched_at: now(),
        scores,
    };
    let n = snap.scores.len();
    if let Ok(text) = serde_json::to_string(&snap) {
        let _ = std::fs::write(home.join(FILE), text);
    }
    if let Ok(mut g) = cache().write() {
        *g = Some(Arc::new(snap));
    }
    Ok(n)
}

async fn fetch(key: &str) -> Result<HashMap<String, f64>, String> {
    let client = neo_core::outbound::client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("neo/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "client".to_owned())?;
    let mut scores = HashMap::new();
    for page in 1..=MAX_PAGES {
        let resp = client
            .get(URL)
            .query(&[("page", page)])
            .header("x-api-key", key)
            .header("accept", "application/json")
            .send()
            .await
            .map_err(|_| "Artificial Analysis is unreachable".to_owned())?;
        if !resp.status().is_success() {
            return Err(format!("Artificial Analysis answered {}", resp.status()));
        }
        let body = resp
            .bytes()
            .await
            .map_err(|_| "unreadable answer".to_owned())?;
        let doc: Value =
            serde_json::from_slice(&body).map_err(|_| "unreadable answer".to_owned())?;
        let has_more = absorb(&doc, &mut scores);
        if !has_more {
            break;
        }
    }
    Ok(scores)
}

/// Ajoute les scores d'une page ; vrai s'il y en a une suivante.
fn absorb(doc: &Value, scores: &mut HashMap<String, f64>) -> bool {
    for m in doc["data"].as_array().into_iter().flatten() {
        let Some(score) = m["evaluations"]["artificial_analysis_intelligence_index"].as_f64()
        else {
            continue;
        };
        // Le slug et le nom désignent le même modèle ; les variantes (« (Max) », « (Reasoning) ») partagent
        // la clé du nom sans parenthèses : on garde la meilleure.
        for field in ["slug", "name"] {
            if let Some(id) = m[field].as_str() {
                let key = neo_core::model_meta::ranking_key(id);
                if !key.is_empty() {
                    let e = scores.entry(key).or_insert(score);
                    *e = e.max(score);
                }
            }
        }
    }
    doc["pagination"]["has_more"].as_bool().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_page_gives_scores_by_ranking_key_and_keeps_the_best_variant() {
        let doc = json!({"pagination": {"has_more": true}, "data": [
            {"slug": "glm-5-3", "name": "GLM-5.3 (Max)", "evaluations": {"artificial_analysis_intelligence_index": 32}},
            {"slug": "glm-5-3-low", "name": "GLM-5.3 (Low)", "evaluations": {"artificial_analysis_intelligence_index": 20}},
            {"slug": "no-score", "name": "No Score", "evaluations": {"artificial_analysis_intelligence_index": null}},
        ]});
        let mut scores = HashMap::new();
        assert!(absorb(&doc, &mut scores));
        let k = neo_core::model_meta::ranking_key("glm-5.3");
        assert_eq!(scores.get(&k), Some(&32.0));
        assert!(!scores.contains_key(&neo_core::model_meta::ranking_key("no-score")));
    }

    #[tokio::test]
    async fn without_a_key_nothing_is_asked() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = Config::default();
        c.model_ranking.api_key_env = "NEO_TEST_AA_KEY_ABSENT".into();
        assert!(refresh_now(&c, dir.path()).await.is_err());
        c.model_ranking.api_key_env = String::new();
        assert!(refresh_now(&c, dir.path()).await.is_err());
    }
}
