//! `neo doctor --models` et « Vérifier les modèles » (Réglages › Système) : chaque modèle déclaré est-il encore dans
//! la liste que publie son provider ? Un modèle retiré ou renommé se voit ici, avant de faire échouer un tour.
//! Seule la liste des modèles est demandée (gratuit) : aucun modèle n'est appelé.

use std::collections::BTreeMap;
use std::path::Path;

use futures::future::join_all;
use neo_store::config::{Config, PROVIDER_KIND_ANTHROPIC_VERTEX};

use crate::doctor::{check, Check};
use crate::rest::{fetch_models_doc, normalize_catalog, RestError};

/// L'identifiant sans ce qui ne change pas le modèle : casse, `models/` de Google, variante de routage, `:latest`.
fn plain(id: &str) -> String {
    let id = id.trim().to_ascii_lowercase();
    let id = id.strip_prefix("models/").unwrap_or(&id);
    match id.split_once(':') {
        Some((base, "latest" | "nitro" | "floor" | "exacto" | "online")) => base.to_owned(),
        _ => id.to_owned(),
    }
}

/// Un alias sans date (`claude-haiku-4-5`) désigne sa version datée (`claude-haiku-4-5-20251001`).
fn listed(model: &str, ids: &[String]) -> bool {
    let wanted = plain(model);
    // `20251001` ou `2025-10-01`, pas le chiffre d'une version.
    let date = |d: &str| {
        let parts: Vec<usize> = d.split('-').map(str::len).collect();
        matches!(parts[..], [8] | [4, 2, 2]) && d.bytes().all(|b| b.is_ascii_digit() || b == b'-')
    };
    ids.iter().map(|i| plain(i)).any(|i| {
        let rest = i.strip_prefix(&wanted);
        rest.is_some_and(|r| r.is_empty() || r.strip_prefix('-').is_some_and(date))
    })
}

/// Le modèle publié dont le nom ressemble le plus : le même début, au moins sur la moitié du nom.
fn closest<'a>(model: &str, ids: &'a [String]) -> Option<&'a str> {
    let wanted = plain(model);
    let common = |id: &str| {
        wanted
            .bytes()
            .zip(plain(id).bytes())
            .take_while(|(a, b)| a == b)
            .count()
    };
    ids.iter()
        .map(|i| (common(i), i))
        .filter(|(n, _)| *n >= 4 && *n * 2 >= wanted.len())
        // À égalité, le nom le plus court : la version de base, pas une variante.
        .max_by(|a, b| a.0.cmp(&b.0).then(b.1.len().cmp(&a.1.len())))
        .map(|(_, i)| i.as_str())
}

/// Une ligne par provider en ordre, une par modèle qui ne l'est pas.
pub async fn run(config: &Config, home: &Path) -> Vec<Check> {
    let providers = config.effective_providers();
    let mut by: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (alias, m) in config.effective_models() {
        by.entry(m.provider.clone())
            .or_default()
            .push((alias.clone(), m.model.clone()));
    }
    let asked = by.into_iter().map(|(slug, models)| {
        let kind = providers.get(&slug).map(|p| p.kind.clone());
        async move {
            let Some(kind) = kind else {
                let text = format!("{slug}: this provider is not declared");
                return vec![check("models", "fail", text)];
            };
            if kind == PROVIDER_KIND_ANTHROPIC_VERTEX || neo_store::config::is_engine_kind(&kind) {
                let text = format!("{slug}: publishes no model list, not checked");
                return vec![check("models", "ok", text)];
            }
            let ids: Vec<String> = match fetch_models_doc(config, home, &slug, true).await {
                Ok((_, doc)) => normalize_catalog(&doc).into_iter().map(|m| m.id).collect(),
                Err(e) => {
                    let why = match e {
                        RestError::Detail(_, d) => d,
                        _ => "its model list could not be read".to_owned(),
                    };
                    return vec![check("models", "warn", format!("{slug}: {why}"))];
                }
            };
            if ids.is_empty() {
                let text = format!("{slug}: publishes no model list, not checked");
                return vec![check("models", "ok", text)];
            }
            let total = models.len();
            let mut out: Vec<Check> = models
                .into_iter()
                .filter(|(_, m)| !m.is_empty() && !listed(m, &ids))
                .map(|(alias, m)| {
                    let hint =
                        closest(&m, &ids).map_or(String::new(), |c| format!("; closest: {c}"));
                    let text = format!("{alias}: {slug} no longer lists {m}{hint}");
                    check("models", "warn", text)
                })
                .collect();
            if out.is_empty() {
                out.push(check(
                    "models",
                    "ok",
                    format!("{slug}: every declared model is listed ({total})"),
                ));
            }
            out
        }
    });
    join_all(asked).await.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn an_alias_a_variant_or_a_case_is_the_same_model() {
        let l = ids(&[
            "claude-haiku-4-5-20251001",
            "models/gemini-3-pro",
            "x-ai/grok-4.6",
            "llama3:latest",
            "Qwen/Qwen3",
        ]);
        for m in [
            "claude-haiku-4-5",
            "gemini-3-pro",
            "x-ai/grok-4.6:nitro",
            "llama3",
            "qwen/qwen3",
        ] {
            assert!(listed(m, &l), "{m}");
        }
        assert!(!listed("claude-haiku-4", &l));
        assert!(!listed("gemini-3", &l));
    }

    #[test]
    fn the_closest_name_is_offered_only_when_it_looks_alike() {
        let l = ids(&["gpt-5.6-mini", "gpt-5.6", "o9"]);
        assert_eq!(closest("gpt-5.5", &l), Some("gpt-5.6"));
        assert_eq!(closest("mistral-large", &l), None);
    }
}
