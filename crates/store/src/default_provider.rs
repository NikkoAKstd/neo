//! Conversion de l'ancienne forme du provider par défaut (section `llm:` + provider et modèle nommés
//! `default`) vers la forme actuelle : un provider déclaré dans `providers`, désigné par
//! `default_provider`, et un modèle déclaré désigné par `default_model`.
//!
//! La conversion est faite une fois, au démarrage du serveur, avec la même écriture que l'éditeur de
//! configuration (atomique, `config.yaml.bak` de la version précédente, relecture par le chargeur). Les
//! anciens noms (`default`) restent résolus par [`crate::config::Config::effective_providers`] et
//! `effective_models` : sessions, profils et routages qui les citent continuent de marcher.

use std::path::Path;

use serde_json::{json, Value};

use crate::config::{LlmSettings, LEGACY_NAME, PROVIDER_KIND_OPENAI};
use crate::config_edit::{transact, EditError};

/// Nom d'un provider d'après son adresse : `https://api.openai.com/v1` donne `openai`, `https://openrouter.ai/api/v1`
/// donne `openrouter`, une adresse locale donne `local`.
pub fn provider_name_of(base_url: &str) -> String {
    let rest = base_url.split("://").nth(1).unwrap_or(base_url);
    let host = rest
        .split(['/', ':', '?'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_ip = host
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.' || c == '[' || c == ']');
    if host.is_empty() || host == "localhost" || is_ip {
        return "local".into();
    }
    let labels: Vec<&str> = host.split('.').filter(|l| !l.is_empty()).collect();
    let labels: Vec<&str> = match labels.as_slice() {
        [first, rest @ ..] if !rest.is_empty() && matches!(*first, "api" | "www" | "llm") => {
            rest.to_vec()
        }
        all => all.to_vec(),
    };
    let first = labels.first().copied().unwrap_or("provider");
    let name: String = first
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(30)
        .collect();
    if name.is_empty() {
        "provider".into()
    } else {
        name
    }
}

/// Alias d'un modèle d'après son identifiant : `openai/gpt-4o-mini` donne `gpt-4o-mini`.
pub fn model_alias_of(model: &str) -> String {
    let last = model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .to_ascii_lowercase();
    let alias: String = last
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(60)
        .collect();
    if alias.is_empty() {
        "model".into()
    } else {
        alias
    }
}

fn unique(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let free = |n: &str| n != LEGACY_NAME && !taken(n);
    if free(base) {
        return base.to_owned();
    }
    (2..)
        .map(|i| format!("{base}-{i}"))
        .find(|n| free(n))
        .unwrap_or_else(|| base.to_owned())
}

fn norm_url(u: &str) -> String {
    u.trim().trim_end_matches('/').to_ascii_lowercase()
}

fn text(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
}

/// Convertit `llm:` et le provider `default` de `config.yaml`. Renvoie le nom du provider par défaut quand
/// le fichier a été converti, `None` quand il n'y avait rien à faire (déjà converti, ou aucune trace de
/// l'ancienne forme : le provider implicite reste alors celui de `llm:` par défaut).
pub fn migrate(home: &Path) -> Result<Option<String>, EditError> {
    let mut done: Option<String> = None;
    transact(home, |doc| {
        let Value::Object(root) = doc else {
            return Ok(());
        };
        if root.get("default_provider").is_some_and(|v| !v.is_null()) {
            return Ok(());
        }
        let refers_default = root.get("default_model").and_then(Value::as_str) == Some(LEGACY_NAME)
            || root
                .get("models")
                .and_then(Value::as_object)
                .is_some_and(|m| {
                    m.values()
                        .any(|e| text(e.get("provider")) == Some(LEGACY_NAME))
                });
        if !root.contains_key("llm") && !refers_default {
            return Ok(());
        }
        let d = LlmSettings::default();
        let llm = root
            .get("llm")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let base_url = text(llm.get("base_url")).unwrap_or(&d.base_url).to_owned();
        let key_env = text(llm.get("api_key_env"))
            .unwrap_or(&d.api_key_env)
            .to_owned();
        let model = text(llm.get("model")).unwrap_or(&d.model).to_owned();

        let providers = root.entry("providers").or_insert_with(|| json!({}));
        if !providers.is_object() {
            return Err("providers must be a map".into());
        }
        let providers = providers.as_object_mut().expect("objet vérifié");
        let equivalent = providers.iter().find_map(|(n, p)| {
            let same_kind = text(p.get("kind")).is_none_or(|k| k == PROVIDER_KIND_OPENAI);
            (n != LEGACY_NAME
                && same_kind
                && norm_url(text(p.get("base_url")).unwrap_or("")) == norm_url(&base_url)
                && text(p.get("api_key_env")).unwrap_or("") == key_env)
                .then(|| n.clone())
        });
        let name = match equivalent {
            Some(n) => n,
            None => {
                let n = unique(&provider_name_of(&base_url), |c| providers.contains_key(c));
                providers.insert(
                    n.clone(),
                    json!({"kind": PROVIDER_KIND_OPENAI, "base_url": base_url, "api_key_env": key_env}),
                );
                n
            }
        };

        let models = root.entry("models").or_insert_with(|| json!({}));
        if !models.is_object() {
            return Err("models must be a map".into());
        }
        let models = models.as_object_mut().expect("objet vérifié");
        for e in models.values_mut() {
            if text(e.get("provider")) == Some(LEGACY_NAME) {
                if let Some(o) = e.as_object_mut() {
                    o.insert("provider".into(), Value::String(name.clone()));
                }
            }
        }
        let alias = models
            .iter()
            .find(|(_, e)| {
                text(e.get("provider")) == Some(name.as_str())
                    && text(e.get("model")) == Some(model.as_str())
            })
            .map(|(a, _)| a.clone())
            .unwrap_or_else(|| {
                let a = unique(&model_alias_of(&model), |c| models.contains_key(c));
                models.insert(a.clone(), json!({"provider": name, "model": model}));
                a
            });
        if models.is_empty() {
            root.remove("models");
        }
        let default_model = root.get("default_model").and_then(Value::as_str);
        if default_model.is_none() || default_model == Some(LEGACY_NAME) {
            root.insert("default_model".into(), Value::String(alias));
        }
        root.insert("default_provider".into(), Value::String(name.clone()));
        root.remove("llm");
        done = Some(name);
        Ok::<(), String>(())
    })?;
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_from_the_host() {
        assert_eq!(
            provider_name_of("https://openrouter.ai/api/v1"),
            "openrouter"
        );
        assert_eq!(provider_name_of("https://api.openai.com/v1"), "openai");
        assert_eq!(provider_name_of("http://127.0.0.1:11434/v1"), "local");
        assert_eq!(
            provider_name_of("https://litellm.example.com/v1"),
            "litellm"
        );
        assert_eq!(model_alias_of("openai/gpt-4o-mini"), "gpt-4o-mini");
        assert_eq!(model_alias_of("Weird Name!"), "weird-name");
    }
}
