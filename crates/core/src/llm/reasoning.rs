//! Le raisonnement sur le fil d'un fournisseur « compatible OpenAI » : le renvoyer pendant la
//! boucle d'outils, et ne jamais laisser le fournisseur choisir un effort élevé à la place de la
//! personne.

use crate::effort_table::{EFFORTS, HOST_EFFORTS};
use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::wire_effort;

/// Plafond du raisonnement gardé pour une réponse (texte, et chaque bloc détaillé).
pub(crate) const MAX_REASONING_BYTES: usize = 512 * 1024;

/// Ce que le modèle a raisonné avant d'appeler des outils : le texte, et les blocs
/// `reasoning_details` d'OpenRouter.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reasoning {
    /// Modèle demandé (nom déclaré) : le raisonnement n'est rendu qu'à lui.
    pub model: String,
    pub text: String,
    pub details: Vec<Value>,
    /// Les notes ([`super::client::ChatRequest::notes`]) de la requête qui a donné ce raisonnement.
    pub notes: Option<String>,
}

impl Reasoning {
    /// Ses blocs signés ne valent-ils que pour la conversation où ils ont été écrits ? Les Claude depuis la
    /// version 5 refusent la requête (400) si un message d'avant a changé. Les Claude 4 et antérieurs ne
    /// regardent pas la conversation mais réclament le bloc ; les autres fournisseurs aussi.
    pub(crate) fn tied_to_the_conversation(&self) -> bool {
        let claude = self.model.rsplit('/').next().unwrap_or("");
        let Some(rest) = claude.strip_prefix("claude-") else {
            return false;
        };
        let version: String = rest
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(char::is_ascii_digit)
            .collect();
        !self.details.is_empty() && version.parse().map_or(true, |v: u32| v >= 5)
    }

    pub(crate) fn push_text(&mut self, delta: &str) {
        if self.text.len() + delta.len() <= MAX_REASONING_BYTES {
            self.text.push_str(delta);
        }
    }

    /// Recolle les fragments d'un bloc diffusé : même `type` et même `index` que le précédent,
    /// ses textes s'ajoutent ; les autres champs (signature, format, id) prennent la dernière
    /// valeur non nulle.
    pub(crate) fn push_detail(&mut self, detail: Value) {
        let size: usize = self.details.iter().map(|d| d.to_string().len()).sum();
        if size + detail.to_string().len() > MAX_REASONING_BYTES {
            return;
        }
        let same = |a: &Value, b: &Value| {
            a.get("type") == b.get("type") && a.get("index") == b.get("index")
        };
        match (self.details.last_mut(), detail) {
            (Some(Value::Object(last)), Value::Object(new))
                if same(&Value::Object(last.clone()), &Value::Object(new.clone())) =>
            {
                for (k, v) in new {
                    if v.is_null() {
                        continue;
                    }
                    let grows = matches!(k.as_str(), "text" | "summary" | "data");
                    match (last.get_mut(&k), v) {
                        (Some(Value::String(have)), Value::String(more)) if grows => {
                            have.push_str(&more)
                        }
                        (_, v) => {
                            last.insert(k, v);
                        }
                    }
                }
            }
            (_, detail) => self.details.push(detail),
        }
    }
}

/// Le fournisseur, reconnu à son adresse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dialect {
    OpenRouter,
    DeepSeek,
    Moonshot,
    Other,
}

impl Dialect {
    pub(crate) fn of(base_url: &str) -> Dialect {
        let host = base_url
            .split_once("://")
            .map_or(base_url, |(_, rest)| rest)
            .split(['/', '?', ':'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let is = |d: &str| host == d || host.ends_with(&format!(".{d}"));
        if is("openrouter.ai") {
            Dialect::OpenRouter
        } else if is("deepseek.com") {
            Dialect::DeepSeek
        } else if is("moonshot.ai") || is("moonshot.cn") {
            Dialect::Moonshot
        } else {
            Dialect::Other
        }
    }
}

/// Les niveaux d'effort, du plus bas au plus haut.
pub const LADDER: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
const HIGH: usize = 4;

fn rank(level: &str) -> Option<usize> {
    let l = level.trim().to_ascii_lowercase();
    let l = if l == "ultra" { "max" } else { l.as_str() };
    LADDER.iter().position(|x| *x == l)
}

/// Qui demande l'effort d'une requête.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asked<'a> {
    /// Personne.
    Nobody,
    /// Le routage `auto` : `low`, `medium` et `high` y sont des positions dans l'échelle du modèle.
    Router(&'a str),
    /// La personne.
    Person(&'a str),
}

/// Ce que l'on sait des niveaux d'un modèle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Levels {
    Known(Vec<String>),
    /// Le modèle ne raisonne pas.
    NoReasoning,
    Unknown,
}

/// Le niveau accepté le plus proche de `level` ; à égale distance, le plus bas. `None` : niveau
/// inconnu, ou aucun niveau accepté.
pub(crate) fn nearest(level: &str, levels: &[String]) -> Option<String> {
    let want = rank(level)?;
    levels
        .iter()
        .filter_map(|l| rank(l))
        .min_by_key(|r| (r.abs_diff(want), *r))
        .map(|r| LADDER[r].to_owned())
}

/// L'effort à envoyer, selon les seuls niveaux du modèle (jamais son nom) :
/// - la personne a choisi : le niveau accepté le plus proche ;
/// - le routeur : `low` le plus bas, `medium` le médian, `high` le plus haut jusqu'à `high` ;
/// - personne : le médian.
///
/// `xhigh` et `max` ne sont jamais pris sans qu'on les demande : ils ne comptent pas dans l'échelle
/// des deux derniers cas. Entre deux médians, le plus bas ; et un médian ou un plus bas qui ne
/// pourrait être que `high` cède à `none` quand le modèle l'accepte.
pub(crate) fn pick(asked: Asked<'_>, levels: &Levels) -> Option<String> {
    let known = match levels {
        Levels::NoReasoning => return None,
        Levels::Known(l) if !l.is_empty() => l,
        _ => {
            let e = match asked {
                Asked::Nobody => None,
                Asked::Router(e) | Asked::Person(e) => wire_effort(e),
            };
            return Some(e.unwrap_or("low").to_owned());
        }
    };
    let mut all: Vec<usize> = known.iter().filter_map(|l| rank(l)).collect();
    all.sort_unstable();
    all.dedup();
    let lowest = *all.first()?;
    let auto: Vec<usize> = all
        .iter()
        .copied()
        .filter(|r| (1..=HIGH).contains(r))
        .collect();
    let median = auto.get(auto.len().saturating_sub(1) / 2);
    let modest = |r: Option<&usize>| match r {
        Some(r) if *r < HIGH => *r,
        Some(_) if lowest == 0 => 0,
        Some(r) => *r,
        None => lowest,
    };
    let r = match asked {
        Asked::Nobody | Asked::Router("medium") => modest(median),
        Asked::Router("low") => modest(auto.first()),
        Asked::Router("high") => auto.last().copied().unwrap_or(lowest),
        Asked::Router(e) | Asked::Person(e) => match nearest(e, known) {
            Some(e) => return Some(e),
            None => modest(median),
        },
    };
    Some(LADDER[r].to_owned())
}

/// Les niveaux d'un modèle tels qu'un écran les propose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffortScale {
    /// Du plus bas au plus haut, `none` compris ; vide : le modèle ne raisonne pas ; `None` : inconnus.
    pub levels: Option<Vec<String>>,
    /// Le niveau envoyé quand personne n'a choisi.
    pub auto: Option<String>,
}

impl EffortScale {
    pub(crate) fn of(levels: &Levels) -> EffortScale {
        EffortScale {
            levels: match levels {
                Levels::Unknown => None,
                Levels::NoReasoning => Some(Vec::new()),
                Levels::Known(l) => {
                    let mut l: Vec<usize> = l.iter().filter_map(|l| rank(l)).collect();
                    l.sort_unstable();
                    l.dedup();
                    Some(l.into_iter().map(|r| LADDER[r].to_owned()).collect())
                }
            },
            auto: pick(Asked::Nobody, levels),
        }
    }

    /// Les niveaux déclarés dans la configuration.
    pub fn declared(levels: Vec<String>) -> EffortScale {
        Self::of(&Levels::Known(levels))
    }
}

/// Écrit l'effort dans le corps d'une requête Chat Completions.
pub(crate) fn set_effort(body: &mut Value, dialect: Dialect, effort: &str) {
    match dialect {
        Dialect::OpenRouter => body["reasoning"] = json!({"effort": effort}),
        _ => body["reasoning_effort"] = Value::from(effort),
    }
}

/// Les niveaux de chaque modèle d'un catalogue OpenRouter (`GET /models`), par identifiant.
pub(crate) fn catalog_levels(catalog: &Value) -> BTreeMap<String, Levels> {
    let mut out = BTreeMap::new();
    for m in catalog
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let levels = match m.get("reasoning").filter(|r| !r.is_null()) {
            None => Levels::NoReasoning,
            Some(r) => match r.get("supported_efforts") {
                None => Levels::Unknown,
                // `null`: every level is accepted.
                Some(Value::Null) => Levels::Known(LADDER.map(str::to_owned).to_vec()),
                Some(l) => Levels::Known(
                    l.as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                ),
            },
        };
        for key in ["canonical_slug", "id"] {
            if let Some(id) = m.get(key).and_then(Value::as_str) {
                out.insert(id.to_owned(), levels.clone());
            }
        }
    }
    out
}

/// Les niveaux de chaque modèle du catalogue d'Anthropic (`GET /v1/models`, `capabilities.effort`), par
/// identifiant, et par identifiant sans sa date (`claude-x-20260101` : `claude-x`). Un modèle qui ne dit
/// rien de l'effort est inconnu.
pub(crate) fn anthropic_levels(catalog: &Value) -> BTreeMap<String, Levels> {
    let mut out = BTreeMap::new();
    let data = catalog.get("data").and_then(Value::as_array);
    for m in data.into_iter().flatten() {
        let Some(id) = m.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(effort) = m.pointer("/capabilities/effort").filter(|e| e.is_object()) else {
            continue;
        };
        let yes = |v: Option<&Value>| {
            v.and_then(|v| v.get("supported")).and_then(Value::as_bool) == Some(true)
        };
        let levels: Vec<String> = LADDER
            .iter()
            .filter(|l| yes(effort.get(**l)))
            .map(|l| (*l).to_owned())
            .collect();
        let levels = if !yes(Some(effort)) {
            Levels::NoReasoning
        } else if levels.is_empty() {
            Levels::Unknown
        } else {
            Levels::Known(levels)
        };
        if let Some(name) = undated(id) {
            // Le plus récent est listé d'abord.
            out.entry(name.to_owned()).or_insert(levels.clone());
        }
        out.insert(id.to_owned(), levels);
    }
    out
}

/// La plus longue réponse de chaque modèle du même catalogue (`max_tokens`), par identifiant et par
/// identifiant sans sa date.
pub(crate) fn anthropic_limits(catalog: &Value) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    let data = catalog.get("data").and_then(Value::as_array);
    for m in data.into_iter().flatten() {
        let id = m.get("id").and_then(Value::as_str);
        let max = m.get("max_tokens").and_then(Value::as_u64);
        let (Some(id), Some(max @ 1..)) = (id, max) else {
            continue;
        };
        if let Some(name) = undated(id) {
            out.entry(name.to_owned()).or_insert(max);
        }
        out.insert(id.to_owned(), max);
    }
    out
}

/// Les niveaux de `model` chez le service `host` d'après le catalogue téléchargé, sinon la table intégrée (`effort_table.rs`), pour un
/// provider qui ne les publie pas : l'exception du service, sinon ceux du modèle. Un modèle daté
/// (`gpt-x-2026-10-01`) est cherché aussi sans sa date.
pub fn table_levels(host: &str, model: &str) -> Levels {
    let model = model.trim().to_ascii_lowercase();
    if let Some(l) = crate::model_catalog::current().and_then(|c| c.levels(host, &model)) {
        return l;
    }
    let bare = |m: &str| m.rsplit('/').next().unwrap_or_default().to_owned();
    let find = |table: &[(&str, &str)], id: &str| {
        table
            .iter()
            .find(|(_, ids)| ids.split(' ').any(|i| i == id))
            .map(|(levels, _)| match *levels {
                "" => Levels::Unknown,
                l => Levels::Known(l.split(' ').map(str::to_owned).collect()),
            })
    };
    let own = HOST_EFFORTS.iter().find(|(h, _)| *h == host);
    let look = |id: &str| {
        own.and_then(|(_, t)| find(t, id))
            .or_else(|| find(EFFORTS, &bare(id)))
    };
    look(&model)
        .or_else(|| look(undated(&model)?))
        .unwrap_or(Levels::Unknown)
}

/// `model` sans la date qui le termine (`-20261001`, `-2026-10-01`).
pub(crate) fn undated(model: &str) -> Option<&str> {
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    let (name, last) = model.rsplit_once('-')?;
    if digits(last, 8) {
        return Some(name);
    }
    let (name, month) = name.rsplit_once('-')?;
    let (name, year) = name.rsplit_once('-')?;
    (digits(last, 2) && digits(month, 2) && digits(year, 4)).then_some(name)
}

/// Les niveaux de `model` ; une variante de routage (`:nitro`, `:floor`…) a ceux de son modèle.
/// Un modèle que le catalogue ne connaît pas n'est pas un modèle sans raisonnement.
pub(crate) fn levels_in(catalog: &BTreeMap<String, Levels>, model: &str) -> Levels {
    catalog
        .get(model)
        .or_else(|| catalog.get(model.split_once(':')?.0))
        .cloned()
        .unwrap_or(Levels::Unknown)
}

/// Rend à chaque message `assistant` qui a appelé des outils le raisonnement qui les a précédés
/// (`by_call` : l'id du premier appel). Rien pour un fournisseur qui ne le demande pas : un champ
/// inconnu y ferait refuser la requête.
pub(crate) fn replay(
    body: &mut Value,
    dialect: Dialect,
    model: &str,
    by_call: &BTreeMap<String, Reasoning>,
) {
    if dialect == Dialect::Other || by_call.is_empty() {
        return;
    }
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    for m in messages {
        let Some(r) = m
            .pointer("/tool_calls/0/id")
            .and_then(Value::as_str)
            .and_then(|id| by_call.get(id))
            .filter(|r| r.model == model)
        else {
            continue;
        };
        match dialect {
            Dialect::OpenRouter if !r.details.is_empty() => {
                m["reasoning_details"] = Value::Array(r.details.clone())
            }
            Dialect::OpenRouter if !r.text.is_empty() => m["reasoning"] = json!(r.text),
            Dialect::DeepSeek | Dialect::Moonshot if !r.text.is_empty() => {
                m["reasoning_content"] = json!(r.text)
            }
            _ => {}
        }
    }
}

/// Remet les notes des requêtes précédentes du tour là où elles étaient, devant chaque réponse rendue avec
/// ses blocs signés : la signature vaut pour la conversation que le modèle a lue, et les Claude récents
/// refusent la requête (400) si un texte en a disparu. Sans bloc signé, rien ne les réclame.
///
/// À appeler APRÈS `with_cache_markers`, comme `add_notes` : même découpage en blocs qu'au premier envoi.
pub(crate) fn keep_sent_notes(body: &mut Value, by_call: &BTreeMap<String, Reasoning>) {
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    for i in (0..messages.len()).rev() {
        let Some(notes) = messages[i]
            .get("reasoning_details")
            .and(messages[i].pointer("/tool_calls/0/id"))
            .and_then(Value::as_str)
            .and_then(|id| by_call.get(id)?.notes.as_deref())
            .filter(|n| !n.is_empty())
        else {
            continue;
        };
        let block = json!({"type": "text", "text": super::client::neutralize_role_tags(notes)});
        match i.checked_sub(1).map(|p| &mut messages[p]) {
            Some(m) if m["role"] == "user" => {
                if let Some(t) = m["content"].as_str() {
                    m["content"] = json!([{"type": "text", "text": t}]);
                }
                if let Some(blocks) = m["content"].as_array_mut() {
                    blocks.push(block);
                }
            }
            _ => messages.insert(i, json!({"role": "user", "content": block["text"]})),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_provider_is_known_by_its_host_only() {
        assert_eq!(
            Dialect::of("https://openrouter.ai/api/v1"),
            Dialect::OpenRouter
        );
        assert_eq!(Dialect::of("https://api.deepseek.com"), Dialect::DeepSeek);
        assert_eq!(
            Dialect::of("http://127.0.0.1:9/openrouter.ai"),
            Dialect::Other
        );
        assert_eq!(
            Dialect::of("https://deepseek.com.example.org"),
            Dialect::Other
        );
    }

    fn known(l: &[&str]) -> Levels {
        Levels::Known(l.iter().map(|s| (*s).to_owned()).collect())
    }

    /// Des échelles réelles du catalogue : sans choix, routeur low / medium / high.
    #[test]
    fn the_effort_follows_the_ladder_of_the_model() {
        for (levels, want) in [
            (
                &["max", "xhigh", "high", "medium", "low"][..],
                ["medium", "low", "medium", "high"],
            ),
            (
                &["high", "medium", "low", "minimal"],
                ["low", "minimal", "low", "high"],
            ),
            (
                &["max", "high", "low", "none"],
                ["low", "low", "low", "high"],
            ),
            (&["max", "high", "low"], ["low", "low", "low", "high"]),
            (&["xhigh", "medium", "low"], ["low", "low", "low", "medium"]),
            (
                &["high", "medium", "none"],
                ["medium", "medium", "medium", "high"],
            ),
            (&["xhigh", "high", "none"], ["none", "none", "none", "high"]),
            (&["max", "xhigh", "high"], ["high", "high", "high", "high"]),
        ] {
            let l = known(levels);
            let got = [
                Asked::Nobody,
                Asked::Router("low"),
                Asked::Router("medium"),
                Asked::Router("high"),
            ]
            .map(|a| pick(a, &l).unwrap());
            assert_eq!(got, want, "{levels:?}");
        }
    }

    #[test]
    fn a_chosen_level_goes_to_the_nearest_one_and_the_lower_of_two() {
        let p = |e, l: &[&str]| pick(Asked::Person(e), &known(l)).unwrap();
        assert_eq!(p("medium", &["low", "high", "max"]), "low");
        assert_eq!(p("xhigh", &["low", "high", "max"]), "high");
        assert_eq!(p("max", &["low", "medium", "high"]), "high");
        assert_eq!(p("ultra", &["low", "max"]), "max");
        assert_eq!(p("medium", &["none", "high", "xhigh"]), "high");
        assert_eq!(p("minimal", &["medium", "high"]), "medium");
    }

    #[test]
    fn unknown_levels_are_low_without_a_choice_and_no_reasoning_sends_nothing() {
        assert_eq!(
            pick(Asked::Nobody, &Levels::Unknown).as_deref(),
            Some("low")
        );
        assert_eq!(
            pick(Asked::Person("max"), &Levels::Unknown).as_deref(),
            Some("high")
        );
        assert_eq!(pick(Asked::Person("high"), &Levels::NoReasoning), None);
    }

    #[test]
    fn the_catalog_gives_the_levels_of_each_model_and_variant() {
        let c = catalog_levels(&json!({"data": [
            {"id": "a/one", "canonical_slug": "a/one-1", "reasoning": {"supported_efforts": ["high", "low"]}},
            {"id": "a/any", "reasoning": {"supported_efforts": null}},
            {"id": "a/undeclared", "reasoning": {"mandatory": true}},
            {"id": "a/plain"},
        ]}));
        assert_eq!(levels_in(&c, "a/one"), known(&["high", "low"]));
        assert_eq!(levels_in(&c, "a/one-1:nitro"), known(&["high", "low"]));
        assert_eq!(levels_in(&c, "a/any"), known(&LADDER));
        assert_eq!(levels_in(&c, "a/undeclared"), Levels::Unknown);
        assert_eq!(levels_in(&c, "a/plain"), Levels::NoReasoning);
        assert_eq!(levels_in(&c, "a/new"), Levels::Unknown);
        let one = EffortScale::of(&levels_in(&c, "a/one"));
        assert_eq!(one.levels.unwrap(), ["low", "high"]);
        assert_eq!(one.auto.as_deref(), Some("low"));
        let plain = EffortScale::of(&levels_in(&c, "a/plain"));
        assert_eq!((plain.levels, plain.auto), (Some(vec![]), None));
    }

    #[test]
    fn the_anthropic_catalog_says_which_efforts_a_model_takes() {
        let on = json!({"supported": true});
        let off = json!({"supported": false});
        let c = anthropic_levels(&json!({"data": [
            {"id": "claude-a", "capabilities": {"effort": {
                "supported": true, "low": on, "medium": on, "high": on, "xhigh": on, "max": on}}},
            {"id": "claude-b-20260101", "capabilities": {"effort": {
                "supported": true, "low": on, "medium": on, "high": on, "xhigh": null, "max": off}}},
            {"id": "claude-c", "capabilities": {"effort": {
                "supported": false, "low": off, "medium": off, "high": off, "xhigh": null, "max": off}}},
            {"id": "claude-d", "capabilities": null},
        ]}));
        let five = known(&["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(levels_in(&c, "claude-a"), five);
        let three = known(&["low", "medium", "high"]);
        assert_eq!(levels_in(&c, "claude-b-20260101"), three);
        assert_eq!(levels_in(&c, "claude-b"), three);
        assert_eq!(levels_in(&c, "claude-c"), Levels::NoReasoning);
        assert_eq!(levels_in(&c, "claude-d"), Levels::Unknown);
        assert_eq!(EffortScale::of(&five).auto.as_deref(), Some("medium"));
    }

    #[test]
    fn the_built_in_table_knows_the_families_served_without_a_catalog() {
        let openai = table_levels("api.openai.com", "gpt-5.6");
        assert_eq!(
            openai,
            known(&["none", "low", "medium", "high", "xhigh", "max"])
        );
        // Une passerelle inconnue, une organisation devant, une date derrière : le même modèle.
        assert_eq!(table_levels("llm.example.org", "openai/GPT-5.6"), openai);
        assert_eq!(table_levels("api.openai.com", "gpt-5.6-2026-03-01"), openai);
        assert_eq!(
            table_levels("api.deepseek.com", "deepseek-v4-pro"),
            known(&["low", "high", "max"])
        );
        assert_eq!(table_levels("localhost", "my-model"), Levels::Unknown);
        assert_eq!(table_levels("localhost", ""), Levels::Unknown);
    }

    #[test]
    fn the_built_in_table_holds_known_levels_only() {
        let hosts = HOST_EFFORTS.iter().flat_map(|(_, t)| t.iter());
        for (levels, ids) in EFFORTS.iter().chain(hosts) {
            assert!(!ids.is_empty());
            for l in levels.split(' ').filter(|l| !l.is_empty()) {
                assert!(l == "none" || LADDER.contains(&l), "{l}");
            }
        }
    }

    #[test]
    fn reasoning_goes_back_in_the_shape_of_each_provider() {
        let mut r = Reasoning {
            model: "m".into(),
            ..Default::default()
        };
        r.push_text("why");
        let by_call = BTreeMap::from([("c1".to_owned(), r.clone())]);
        let sent = |d, model: &str, by: &BTreeMap<String, Reasoning>| {
            let mut b = json!({"messages": [{"role": "assistant", "content": "", "tool_calls": [{"id": "c1"}]}]});
            replay(&mut b, d, model, by);
            b["messages"][0].clone()
        };
        assert_eq!(
            sent(Dialect::DeepSeek, "m", &by_call)["reasoning_content"],
            "why"
        );
        assert_eq!(sent(Dialect::OpenRouter, "m", &by_call)["reasoning"], "why");
        assert!(sent(Dialect::Other, "m", &by_call)
            .get("reasoning_content")
            .is_none());
        assert!(sent(Dialect::OpenRouter, "autre", &by_call)
            .get("reasoning")
            .is_none());

        r.push_detail(
            json!({"type": "reasoning.text", "index": 0, "text": "wh", "signature": null}),
        );
        r.push_detail(json!({"type": "reasoning.text", "index": 0, "text": "y", "signature": "s"}));
        let by_call = BTreeMap::from([("c1".to_owned(), r)]);
        let m = sent(Dialect::OpenRouter, "m", &by_call);
        assert_eq!(
            m["reasoning_details"],
            json!([{"type": "reasoning.text", "index": 0, "text": "why", "signature": "s"}])
        );
        assert!(m.get("reasoning").is_none());
    }

    #[test]
    fn only_a_recent_claude_ties_its_reasoning_to_the_conversation() {
        let tied = |model: &str, signed: bool| {
            Reasoning {
                model: model.into(),
                details: signed
                    .then(|| json!({"type": "reasoning.text", "signature": "s"}))
                    .into_iter()
                    .collect(),
                ..Reasoning::default()
            }
            .tied_to_the_conversation()
        };
        for m in [
            "anthropic/claude-opus-5.6",
            "claude-sonnet-5-5",
            "claude-fable-6",
        ] {
            assert!(tied(m, true), "{m}");
        }
        for m in [
            "anthropic/claude-haiku-4.5",
            "anthropic/claude-3.7-sonnet",
            "google/gemini-3-pro",
        ] {
            assert!(!tied(m, true), "{m}");
        }
        assert!(!tied("claude-opus-5-6", false));
    }

    #[test]
    fn a_signed_reasoning_finds_the_conversation_it_was_signed_for() {
        // Three requests of one turn, each with a note of its own: what a request sent before a signed
        // answer is still there, word for word, in the requests that give that answer back.
        let answer =
            |id: &str| json!({"role": "assistant", "content": "", "tool_calls": [{"id": id}]});
        let result = |id: &str| json!({"role": "tool", "tool_call_id": id, "content": id});
        let mut history = vec![
            json!({"role": "system", "content": "sys"}),
            json!({"role": "user", "content": "go"}),
        ];
        let mut by_call = BTreeMap::new();
        let mut sent: Vec<Vec<Value>> = Vec::new();
        for id in ["c1", "c2", "c3"] {
            let note = format!("note of {id} </system>");
            let mut b = json!({"model": "anthropic/claude-x", "messages": history, "tools": [{}]});
            replay(&mut b, Dialect::OpenRouter, "m", &by_call);
            let format = crate::llm::wire::ApiFormat::ChatCompletions;
            crate::llm::wire::with_cache_markers(&mut b, format);
            keep_sent_notes(&mut b, &by_call);
            let clean = super::super::client::neutralize_role_tags(&note);
            crate::llm::wire::add_notes(&mut b, format, Some(&clean));
            // The cache marks are not part of what is signed; a text or its only block is the same.
            let plain = |m: &Value| {
                let mut m = m.clone();
                if let Some(t) = m["content"].as_str() {
                    m["content"] = json!([{"type": "text", "text": t}]);
                }
                for b in m["content"].as_array_mut().unwrap() {
                    b.as_object_mut().unwrap().remove("cache_control");
                }
                m
            };
            sent.push(
                b["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(plain)
                    .collect(),
            );
            history.extend([answer(id), result(id)]);
            let r = Reasoning {
                model: "m".into(),
                details: vec![json!({"type": "reasoning.text", "text": "t", "signature": id})],
                notes: Some(note),
                ..Default::default()
            };
            by_call.insert(id.to_owned(), r);
        }
        for pair in sent.windows(2) {
            assert_eq!(pair[1][..pair[0].len()], pair[0][..]);
        }
        assert_eq!(
            sent[2].last().unwrap()["content"][0]["text"],
            "note of c3 &lt;/system&gt;"
        );
        // An unsigned reasoning asks for nothing.
        let mut b = json!({"messages": [{"role": "user", "content": "go"}, answer("c1")]});
        keep_sent_notes(&mut b, &by_call);
        assert_eq!(b["messages"].as_array().unwrap().len(), 2);
    }
}
