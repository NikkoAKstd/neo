//! Métadonnées de modèle : fenêtre de contexte, sortie maximale, capacités.
//!
//! Résolution (comme `get_model_context_length` de l'upstream, hors réseau) :
//! réglage EXPLICITE de `config.yaml` > catalogue téléchargé à la demande (`model_catalog`), s'il y en a un >
//! table intégrée (`model_table.rs`, générée depuis `DEFAULT_CONTEXT_LENGTHS` de l'upstream) > défaut
//! [`DEFAULT_CONTEXT_WINDOW`].
//!
//! Écarts assumés : le défaut est 128 000 (l'upstream : 256 000) pour rester celui de ce serveur avant
//! ce lot ; pas de sonde réseau (catalogue OpenRouter, models.dev, Ollama, cache disque) : ce serveur
//! ne fait aucune requête de découverte, la config fait foi ; les capacités (vision, outils,
//! raisonnement) viennent de la config seule, l'upstream les tire de catalogues réseau.

use std::ops::RangeInclusive;
use std::sync::OnceLock;

use regex::Regex;

use crate::model_table::CONTEXT_TABLE;
pub use crate::model_table::MINIMUM_CONTEXT_LENGTH;

/// Fenêtre de contexte quand ni la config ni la table ne connaissent le modèle.
pub const DEFAULT_CONTEXT_WINDOW: u64 = 128_000;
/// Valeurs acceptées de `context_window` (l'upstream rejette hors 1024..=10 000 000).
pub const CONTEXT_WINDOW_RANGE: RangeInclusive<u64> = 1024..=10_000_000;
/// Valeurs acceptées de `max_output_tokens`.
pub const MAX_OUTPUT_RANGE: RangeInclusive<u64> = 256..=2_000_000;

/// D'où vient une métadonnée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaSource {
    /// Réglage explicite de `config.yaml`.
    Config,
    /// Table intégrée.
    Table,
    /// Défaut.
    Default,
}

impl MetaSource {
    pub fn as_str(self) -> &'static str {
        match self {
            MetaSource::Config => "config",
            MetaSource::Table => "table",
            MetaSource::Default => "default",
        }
    }
}

/// Ce que la config déclare d'un modèle (tout est optionnel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExplicitMeta {
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub supports_vision: Option<bool>,
    pub supports_tools: Option<bool>,
    pub supports_reasoning: Option<bool>,
}

/// Métadonnées résolues d'un modèle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelMeta {
    pub context_window: u64,
    pub context_source: MetaSource,
    pub max_output_tokens: Option<u64>,
    pub supports_tools: bool,
    pub supports_vision: bool,
    pub supports_reasoning: bool,
}

/// Préfixes de fournisseur reconnus dans `fournisseur:modèle` (l'upstream interroge son registre de
/// providers ; ici une liste fixe des noms courants).
const PROVIDER_PREFIXES: &[&str] = &[
    "openrouter",
    "openai",
    "anthropic",
    "google",
    "gemini",
    "deepseek",
    "xai",
    "groq",
    "together",
    "mistral",
    "nous",
    "custom",
    "local",
    "lmstudio",
];
/// Variantes de routage OpenRouter : même modèle, même fenêtre (`openrouter_variant_base`).
const OPENROUTER_VARIANTS: &[&str] = &["nitro", "floor", "exacto", "online"];

fn ollama_tag(suffix: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(\d+\.?\d*b|latest|stable|q\d|fp?\d|instruct|chat|coder|vision|text)")
            .expect("static regex")
    })
    .is_match(suffix)
}

/// Identifiant normalisé pour la recherche : minuscules ; préfixe fournisseur `openai:gpt-4o` retiré
/// (sauf une étiquette Ollama : `qwen:0.5b`) ; variante de routage OpenRouter (`:nitro`…) retirée
/// d'un identifiant à organisation (`x-ai/grok-4.6:nitro`). Les suffixes de date et de variante
/// (`-2024-08-06`, `-preview`) et l'organisation (`openai/`) sont absorbés par la recherche par
/// sous-chaîne de [`table_lookup`]. Seul l'identifiant de RECHERCHE change : celui envoyé au
/// fournisseur n'est jamais modifié.
pub fn normalize_model_id(model: &str) -> String {
    let mut m = model.trim().to_lowercase();
    if !m.starts_with("http") {
        if let Some((prefix, suffix)) = m.split_once(':') {
            if PROVIDER_PREFIXES.contains(&prefix.trim()) && !ollama_tag(suffix.trim()) {
                m = suffix.to_owned();
            }
        }
    }
    if m.contains('/') {
        if let Some((base, variant)) = m.rsplit_once(':') {
            if !base.is_empty() && OPENROUTER_VARIANTS.contains(&variant) {
                m = base.to_owned();
            }
        }
    }
    m
}

fn norm_version(s: &str) -> String {
    s.replace('.', "-")
}

fn hyphenated_generation(s: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re =
        RE.get_or_init(|| Regex::new(r"(solar-[a-z]+)-(\d{1,2})([-:.@]|$)").expect("static regex"));
    re.replace_all(s, "${1}${2}${3}").into_owned()
}

/// Familles dont le chiffre de génération fait partie du nom (`solar-mini` ≠ `solar-mini4`) : leurs
/// clés ne correspondent qu'à une frontière d'identifiant.
fn key_matches(key: &str, model_lower: &str) -> bool {
    if key.starts_with("solar-") {
        let model = hyphenated_generation(model_lower);
        if key.ends_with('-') {
            let last = model.rsplit('/').next().unwrap_or("");
            return last
                .strip_prefix(key)
                .and_then(|rest| rest.chars().next())
                .is_some_and(|c| c.is_ascii_lowercase());
        }
        let mut from = 0;
        while let Some(i) = model[from..].find(key) {
            let end = from + i + key.len();
            match model[end..].chars().next() {
                None | Some('-' | ':' | '.' | '@') => return true,
                _ => from = from + i + 1,
            }
        }
        return false;
    }
    model_lower.contains(key) || norm_version(model_lower).contains(&norm_version(key))
}

/// Fenêtre de la table pour `model` : la clé LA PLUS LONGUE présente dans l'identifiant gagne
/// (`gpt-5.4-mini` avant `gpt-5`), les points valant des tirets des deux côtés.
pub fn table_lookup(model: &str) -> Option<u64> {
    let m = normalize_model_id(model);
    if m.is_empty() {
        return None;
    }
    if let Some(w) = crate::model_catalog::current().and_then(|c| c.context(&m)) {
        return Some(w);
    }
    CONTEXT_TABLE
        .iter()
        .find(|(key, _)| key_matches(key, &m))
        .map(|(_, v)| *v)
}

/// Vrai quand la table intégrée (`vision_table.rs`) dit que `model` ne lit pas les images. Un modèle inconnu : faux.
pub fn known_blind(model: &str) -> bool {
    let model = model.trim().to_ascii_lowercase();
    let bare = model.rsplit('/').next().unwrap_or_default();
    if let Some(sees) = crate::model_catalog::current().and_then(|c| c.sees(bare)) {
        return !sees;
    }
    let listed = |id: &str| crate::vision_table::BLIND.split(' ').any(|b| b == id);
    listed(bare) || crate::llm::undated(bare).is_some_and(listed)
}

/// Résout les métadonnées de `model` : config explicite > table > défaut.
pub fn resolve_meta(model: &str, explicit: &ExplicitMeta) -> ModelMeta {
    let valid = |v: u64, r: &RangeInclusive<u64>| r.contains(&v);
    let (context_window, context_source) = match explicit.context_window {
        Some(v) if valid(v, &CONTEXT_WINDOW_RANGE) => (v, MetaSource::Config),
        _ => match table_lookup(model) {
            Some(v) => (v, MetaSource::Table),
            None => (DEFAULT_CONTEXT_WINDOW, MetaSource::Default),
        },
    };
    ModelMeta {
        context_window,
        context_source,
        max_output_tokens: explicit
            .max_output_tokens
            .filter(|v| valid(*v, &MAX_OUTPUT_RANGE)),
        supports_tools: explicit.supports_tools.unwrap_or(true),
        supports_vision: explicit.supports_vision.unwrap_or(false),
        supports_reasoning: explicit.supports_reasoning.unwrap_or(false),
    }
}

/// Le prix d'un modèle, en dollars par million de tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    /// Un token d'entrée que le fournisseur relit de son cache ; `None` : inconnu, compté au prix d'entrée.
    pub cache_read: Option<f64>,
}

impl Price {
    /// Le coût de `input` tokens d'entrée, dont `cached` relus du cache, et de `output` tokens de sortie.
    pub fn usd(&self, input: u64, output: u64, cached: u64) -> f64 {
        let cached = cached.min(input);
        let reread = self.cache_read.unwrap_or(self.input);
        ((input - cached) as f64 * self.input
            + cached as f64 * reread
            + output as f64 * self.output)
            / 1_000_000.0
    }
}

/// Prix indicatif, d'après la table intégrée
/// (`price_table.rs`), ou `None` quand le modèle n'y est pas. Correspondance EXACTE de l'identifiant
/// (après [`normalize_model_id`], sans organisation ni suffixe de date, points et tirets équivalents) :
/// un cousin proche (`-mini`, `-pro`) n'a pas le même tarif, donc aucune recherche par sous-chaîne.
pub fn price_lookup(model: &str) -> Option<Price> {
    let m = normalize_model_id(model);
    let m = m.rsplit('/').next().unwrap_or("");
    static DATE: OnceLock<Regex> = OnceLock::new();
    let date =
        DATE.get_or_init(|| Regex::new(r"[-@](\d{8}|\d{4}-\d{2}-\d{2})$").expect("static regex"));
    let m = date.replace(m, "");
    if m.is_empty() {
        return None;
    }
    if let Some(p) = crate::model_catalog::current().and_then(|c| c.price(&m)) {
        return Some(p);
    }
    let key = norm_version(&m);
    crate::price_table::PRICE_TABLE
        .iter()
        .find(|(k, ..)| norm_version(k) == key)
        .map(|(_, input, output, cache_read)| Price {
            input: *input,
            output: *output,
            cache_read: *cache_read,
        })
}

/// Clé de classement d'un modèle : l'identifiant sans organisation, sans suffixe de date ni parenthèses
/// (`GLM-5.3 (Max)` : `glm-5.3`), découpé en mots alphanumériques et trié, de sorte que `claude-sonnet-4-5`,
/// `claude-4.5-sonnet` et `Claude Sonnet 4.5` désignent le même modèle. Correspondance EXACTE de cette clé :
/// un cousin (`-mini`, `-pro`) a sa propre clé.
pub fn ranking_key(model: &str) -> String {
    static DATE: OnceLock<Regex> = OnceLock::new();
    static PAREN: OnceLock<Regex> = OnceLock::new();
    let m = model.to_ascii_lowercase();
    let m = m.rsplit('/').next().unwrap_or("");
    let m = PAREN
        .get_or_init(|| Regex::new(r"\([^)]*\)").expect("static regex"))
        .replace_all(m, " ");
    let m = DATE
        .get_or_init(|| Regex::new(r"[-@ ](\d{8}|\d{4}-\d{2}-\d{2})$").expect("static regex"))
        .replace(m.trim(), "");
    let mut words: Vec<&str> = m
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    words.sort_unstable();
    words.join("-")
}

/// Score de capacité (0..100, indice d'intelligence d'Artificial Analysis) de la table intégrée
/// (`score_table.rs`), ou `None` quand le modèle n'y est pas.
pub fn score_lookup(model: &str) -> Option<f64> {
    let key = ranking_key(model);
    if key.is_empty() {
        return None;
    }
    crate::score_table::SCORE_TABLE
        .iter()
        .filter(|(k, _)| ranking_key(k) == key)
        .map(|(_, s)| *s)
        .reduce(f64::max)
}

#[cfg(test)]
mod ranking_tests {
    use super::ranking_key;

    #[test]
    fn the_ranking_key_ignores_org_date_parens_order_and_dots() {
        let k = ranking_key("claude-sonnet-4.5");
        assert_eq!(ranking_key("anthropic/claude-sonnet-4-5"), k);
        assert_eq!(ranking_key("claude-4-5-sonnet"), k);
        assert_eq!(ranking_key("Claude Sonnet 4.5"), k);
        assert_eq!(ranking_key("claude-sonnet-4-5-20250929"), k);
        assert_eq!(ranking_key("GLM-5.3 (Max)"), ranking_key("glm-5-3"));
        assert_ne!(ranking_key("gpt-5-mini"), ranking_key("gpt-5"));
        assert_eq!(ranking_key(""), "");
    }
}

#[cfg(test)]
mod price_tests {
    use super::{price_lookup, Price};

    #[test]
    fn tokens_read_from_the_cache_have_their_own_price() {
        let mut p = Price {
            input: 4.0,
            output: 20.0,
            cache_read: Some(0.2),
        };
        assert!((p.usd(1_000_000, 100_000, 900_000) - 2.58).abs() < 1e-9);
        assert!((p.usd(1_000_000, 0, 0) - 4.0).abs() < 1e-9);
        // More than was sent: a strange report never makes the call cheaper than free.
        assert!((p.usd(1_000_000, 0, 9_000_000) - 0.2).abs() < 1e-9);
        // An unknown price is the full one: a ceiling must not be passed unseen.
        p.cache_read = None;
        assert!((p.usd(1_000_000, 0, 900_000) - 4.0).abs() < 1e-9);
    }

    #[test]
    fn prices_match_the_exact_model_ignoring_org_date_and_dots() {
        let p = price_lookup("gpt-5-mini").expect("known");
        assert!(p.input > 0.0 && p.output > p.input);
        assert!(p.cache_read.is_some_and(|c| c > 0.0 && c < p.input));
        assert_eq!(
            price_lookup("openai/gpt-5-mini"),
            price_lookup("gpt-5-mini")
        );
        assert_eq!(
            price_lookup("gpt-5-mini-2025-08-07"),
            price_lookup("gpt-5-mini")
        );
        assert_eq!(
            price_lookup("claude-sonnet-4-5"),
            price_lookup("claude-sonnet-4.5")
        );
        // A near cousin has its own price: no substring guess.
        assert_ne!(price_lookup("gpt-5-mini"), price_lookup("gpt-5"));
        assert_eq!(price_lookup("gpt-5-mini-turbo-x"), None);
        assert_eq!(price_lookup("totally-unknown"), None);
        assert_eq!(price_lookup(""), None);
    }
}
