//! Créneaux de modèles « auxiliaires » (`/api/model/auxiliary`) : validation et résolution.
//!
//! Un créneau (`voice_chat`, `vision`, `compression`, `title_generation`, ...) est enregistré par
//! profil dans `profile_settings` (`auxiliary.<tâche>`). [`resolve_aux_model`] est le point d'accès
//! central : le modèle du créneau quand il est réglé et valide, sinon le modèle principal (la
//! sémantique « auto » de l'upstream, `_resolve_task_provider_model` : `provider: auto` et
//! `model: ""` suivent le modèle du chat).
//!
//! Sécurité (comme le plancher) : un créneau ne peut désigner QUE un modèle déclaré dans
//! `config.yaml` (alias de `models:`, ou identifiant d'un modèle déclaré chez le provider nommé).
//! Une `base_url` n'est acceptée que si elle est celle du provider déclaré : jamais une URL
//! arbitraire, donc jamais une clé d'API envoyée ailleurs que chez un provider déjà configuré.
//! `reasoning_effort` est validé et enregistré ; il n'est pas encore envoyé aux fournisseurs (le
//! client de chat n'a pas de paramètre de raisonnement).
//!
//! # Résolution du modèle d'un usage
//! [`resolve_model_for`] est LE point d'accès : pour un usage (`title`, `compression`, `delegation`,
//! `cron`, `kanban`, `orchestrator`...) et un profil, il rend un alias DÉCLARÉ. Ordre, le premier
//! qui existe, est déclaré et PERMIS au profil (`models.allowed`) gagne :
//! 1. la surcharge explicite de l'objet (modèle d'une tâche Kanban, d'un job cron) : une surcharge
//!    refusée (inconnue ou non permise) est une ERREUR, jamais ignorée ;
//! 2. le créneau auxiliaire du profil (`profile_settings`, `POST /api/model/set scope=auxiliary`) ;
//! 3. `routing.<usage>` de `config.yaml`, puis `routing.default` (usages câblés seulement) ;
//! 4. le modèle de l'objet quand il en a un (le modèle de la session pour un titre ou un résumé) ;
//! 5. le `default_model` du profil, 6. le `default_model` global, 7. `llm.model` ;
//! 8. à défaut de permis : le premier modèle de la liste permise du profil.
//!
//! Créneaux câblés : `compression` (résumé de compression, manuelle et automatique),
//! `title_generation` (titre automatique d'une session) et `session_search` (résumé des résultats
//! de l'outil du même nom, seulement quand le créneau ou `routing.session_search` est réglé). Les
//! autres (`voice_chat`, `vision`, `skills_hub`, `mcp`, `approval`) sont enregistrés mais aucune
//! fonction du serveur ne les lit encore.

use neo_store::config::Config;
use neo_store::Store;
use serde_json::Value;

/// Créneaux que chaque profil propose.
pub const AUX_TASKS: [&str; 8] = [
    "voice_chat",
    "vision",
    "compression",
    "title_generation",
    "session_search",
    "skills_hub",
    "mcp",
    "approval",
];
/// Créneaux qu'une fonction du serveur lit.
pub const WIRED_TASKS: [&str; 4] = [
    "compression",
    "title_generation",
    "session_search",
    "skills_hub",
];
/// Niveaux de raisonnement acceptés (`none` coupe le raisonnement).
pub const REASONING_EFFORTS: [&str; 8] = [
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

/// D'où vient le modèle résolu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuxSource {
    /// Le créneau de la tâche.
    Slot,
    /// Le modèle principal (créneau absent, « auto », ou invalide).
    Main,
}

/// Le modèle d'une tâche auxiliaire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuxModel {
    /// Nom à donner au routeur de modèles : un alias déclaré, ou l'identifiant brut du modèle
    /// principal d'une session ancienne.
    pub model: String,
    pub source: AuxSource,
    pub reasoning_effort: Option<String>,
}

/// Un créneau comme `/api/model/set` le reçoit.
#[derive(Debug, Clone, Default)]
pub struct SlotInput<'a> {
    pub provider: &'a str,
    pub model: &'a str,
    pub base_url: &'a str,
    pub reasoning_effort: &'a str,
}

fn is_auto(provider: &str) -> bool {
    matches!(provider.trim().to_ascii_lowercase().as_str(), "" | "auto")
}

/// The same endpoint: `localhost`, `127.0.0.1` and `::1` are one host (upstream v0.23.6), the rest
/// is compared as written (without a trailing `/`).
fn same_url(a: &str, b: &str) -> bool {
    fn norm(u: &str) -> String {
        let u = u.trim().trim_end_matches('/');
        match url::Url::parse(u) {
            Ok(mut p) => {
                if matches!(p.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")) {
                    let _ = p.set_host(Some("localhost"));
                }
                p.as_str().trim_end_matches('/').to_owned()
            }
            Err(_) => u.to_owned(),
        }
    }
    norm(a) == norm(b)
}

#[cfg(test)]
mod same_url_tests {
    use super::same_url;

    #[test]
    fn loopback_names_are_one_host() {
        assert!(same_url(
            "http://localhost:8080/v1/",
            "http://127.0.0.1:8080/v1"
        ));
        assert!(same_url("http://[::1]:8080/v1", "http://localhost:8080/v1"));
        assert!(!same_url(
            "http://localhost:8080/v1",
            "http://localhost:8081/v1"
        ));
        assert!(!same_url(
            "http://localhost:8080/v1",
            "https://localhost:8080/v1"
        ));
        assert!(!same_url("http://example.com/v1", "http://127.0.0.1/v1"));
        assert!(same_url("not a url", "not a url/"));
    }
}

/// L'alias déclaré que désigne un créneau, ou la raison du refus (texte fixe).
///
/// - `provider` « auto »/vide et `model` vide : « suit le modèle principal » (`Ok(None)`) ;
/// - `model` est un alias déclaré (et `provider`, s'il est donné, est celui de l'alias) ;
/// - `model` est l'identifiant d'un modèle déclaré chez `provider` ;
/// - `provider` seul : le premier modèle déclaré de ce provider ;
/// - `base_url`, si donnée, est celle du provider du modèle retenu.
pub fn slot_target(config: &Config, slot: &SlotInput<'_>) -> Result<Option<String>, &'static str> {
    let (provider, model) = (slot.provider.trim(), slot.model.trim());
    if is_auto(provider) && model.is_empty() {
        return Ok(None);
    }
    let models = config.effective_models();
    let providers = config.effective_providers();
    let pinned = (!is_auto(provider)).then_some(provider);
    if let Some(p) = pinned {
        if !providers.contains_key(p) {
            return Err("unknown provider");
        }
    }
    let alias = if model.is_empty() {
        // Un provider sans modèle : son premier modèle déclaré.
        let p = pinned.ok_or("unknown model")?;
        models
            .iter()
            .find(|(_, m)| m.provider == p)
            .map(|(a, _)| a.clone())
            .ok_or("this provider serves no declared model")?
    } else {
        models
            .get(model)
            .filter(|m| pinned.is_none_or(|p| m.provider == p))
            .map(|_| model.to_owned())
            .or_else(|| {
                models
                    .iter()
                    .find(|(_, m)| m.model == model && pinned.is_none_or(|p| m.provider == p))
                    .map(|(a, _)| a.clone())
            })
            .ok_or("unknown model")?
    };
    let entry = &models[&alias];
    if !slot.base_url.trim().is_empty() {
        let declared = providers
            .get(&entry.provider)
            .map(|p| p.base_url.as_str())
            .unwrap_or("");
        if !same_url(slot.base_url, declared) {
            return Err("base_url must be the endpoint declared for the provider in config.yaml");
        }
    }
    Ok(Some(alias))
}

/// Valide un créneau avant de l'enregistrer.
pub fn validate_slot(config: &Config, slot: &SlotInput<'_>) -> Result<(), &'static str> {
    slot_target(config, slot)?;
    let effort = slot.reasoning_effort.trim();
    if !effort.is_empty() && !REASONING_EFFORTS.contains(&effort.to_ascii_lowercase().as_str()) {
        return Err(
            "reasoning_effort must be one of: none, minimal, low, medium, high, xhigh, max, ultra",
        );
    }
    Ok(())
}

fn text<'a>(slot: &'a Value, key: &str) -> &'a str {
    slot.get(key).and_then(Value::as_str).unwrap_or("").trim()
}

/// Le modèle de la tâche pour le profil : celui de son créneau s'il est réglé et valide, sinon
/// `main` (le modèle principal : celui de la session qui demande, ou à défaut celui du profil).
/// Un créneau qui ne désigne plus un modèle déclaré (config modifiée depuis) retombe sur `main`.
pub async fn resolve_aux_model(
    store: &Store,
    config: &Config,
    task: &str,
    profile: &str,
    main: &str,
) -> AuxModel {
    let doc = store.profile_settings(profile).await.unwrap_or_default();
    let slot = doc
        .get("auxiliary")
        .and_then(|a| a.get(task))
        .cloned()
        .unwrap_or(Value::Null);
    resolve_slot(config, &slot, main)
}

/// [`resolve_aux_model`] sur le créneau déjà lu (pure).
pub fn resolve_slot(config: &Config, slot: &Value, main: &str) -> AuxModel {
    let input = SlotInput {
        provider: text(slot, "provider"),
        model: text(slot, "model"),
        base_url: text(slot, "base_url"),
        reasoning_effort: "",
    };
    let effort = Some(text(slot, "reasoning_effort").to_owned()).filter(|e| !e.is_empty());
    match slot_target(config, &input) {
        Ok(Some(alias)) => AuxModel {
            model: alias,
            source: AuxSource::Slot,
            reasoning_effort: effort,
        },
        // « auto », ou un créneau devenu invalide : le modèle principal.
        _ => AuxModel {
            model: main.to_owned(),
            source: AuxSource::Main,
            reasoning_effort: effort,
        },
    }
}

// ------------------------------------------------------------------ usages des modèles

/// Le créneau auxiliaire qui correspond à un usage de `routing` (les autres usages n'en ont pas).
pub fn slot_of_usage(usage: &str) -> Option<&'static str> {
    Some(match usage {
        "title" => "title_generation",
        "compression" => "compression",
        "vision" => "vision",
        "session_search" => "session_search",
        "skills" => "skills_hub",
        "mcp" => "mcp",
        "approval" => "approval",
        "voice" => "voice_chat",
        _ => return None,
    })
}

/// D'où vient le modèle résolu pour un usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelSource {
    /// La surcharge de l'objet (tâche, job).
    Explicit,
    /// Le créneau auxiliaire du profil.
    Slot,
    /// `routing.<usage>`.
    Routing,
    /// `routing.default`.
    RoutingDefault,
    /// Le modèle de l'objet (de la session).
    Object,
    /// `default_model` du profil.
    ProfileDefault,
    /// `default_model` global ou `llm.model`.
    GlobalDefault,
    /// Premier modèle de la liste permise (rien d'autre n'était permis).
    AllowedFirst,
}

/// Le modèle d'un usage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    /// Alias déclaré (ou, pour une surcharge brute tolérée, l'identifiant tel quel).
    pub model: String,
    pub source: ModelSource,
    pub reasoning_effort: Option<String>,
}

/// Refus d'une surcharge explicite. Messages fixes, sans nom de provider ni clé.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelError {
    #[error("the model is not declared in config.yaml")]
    Unknown,
    #[error("the model is not allowed for this profile (models.allowed)")]
    NotAllowed,
}

/// Ce que demande un usage.
#[derive(Debug, Clone, Default)]
pub struct ModelQuery<'a> {
    pub usage: &'a str,
    pub profile: &'a str,
    /// Surcharge de l'objet (nom d'alias, ou identifiant d'un modèle déclaré).
    pub explicit: Option<&'a str>,
    /// Chez qui `explicit` est cherché quand c'est un identifiant (`provider_override` Kanban).
    pub explicit_provider: Option<&'a str>,
    /// Une surcharge non déclarée passe telle quelle (job cron hérité : l'identifiant brut part au
    /// provider par défaut) ; sans liste permise seulement.
    pub explicit_raw_ok: bool,
    /// Le modèle de l'objet (celui de la session), après routage et avant les défauts.
    pub object: Option<&'a str>,
    /// Les modèles permis (`models.allowed` gelé du profil ou de la session) ; `None` : tous.
    pub allowed: Option<&'a [String]>,
}

/// L'alias déclaré que désigne `name` : un alias, ou l'identifiant d'un modèle déclaré (chez
/// `provider` s'il est donné). `None` : pas déclaré.
pub fn declared_alias(config: &Config, name: &str, provider: Option<&str>) -> Option<String> {
    let name = name.trim();
    let models = config.effective_models();
    let fits = |p: &str| provider.is_none_or(|w| w == p);
    if let Some(m) = models.get(name).filter(|m| fits(&m.provider)) {
        let _ = m;
        return Some(name.to_owned());
    }
    models
        .iter()
        .find(|(_, m)| m.model == name && fits(&m.provider))
        .map(|(a, _)| a.clone())
}

/// Le modèle `name` (alias déclaré, ou identifiant brut mémorisé par une session ancienne) est-il
/// permis ? Sans liste : oui. Avec liste : seulement si c'est un alias permis, ou l'identifiant
/// d'un alias permis. Un nom qui n'est ni l'un ni l'autre n'est jamais permis.
pub fn model_allowed(config: &Config, allowed: Option<&[String]>, name: &str) -> bool {
    let Some(list) = allowed else {
        return true;
    };
    let models = config.effective_models();
    list.iter().any(|a| {
        a == name || (!models.contains_key(name) && models.get(a).is_some_and(|m| m.model == name))
    })
}

/// L'alias à mémoriser pour un nom donné par une personne (`config.set model`) : l'alias lui-même,
/// ou l'alias PERMIS dont c'est l'identifiant. `Err` : refus, avec la raison. Sans liste permise,
/// un nom non déclaré est gardé tel quel (comportement d'avant : identifiant brut).
pub fn pick_session_model(
    config: &Config,
    allowed: Option<&[String]>,
    name: &str,
) -> Result<String, ModelError> {
    let name = name.trim();
    let Some(list) = allowed else {
        return Ok(name.to_owned());
    };
    let models = config.effective_models();
    if models.contains_key(name) {
        return if list.iter().any(|a| a == name) {
            Ok(name.to_owned())
        } else {
            Err(ModelError::NotAllowed)
        };
    }
    list.iter()
        .find(|a| models.get(*a).is_some_and(|m| m.model == name))
        .cloned()
        .ok_or(if declared_alias(config, name, None).is_some() {
            ModelError::NotAllowed
        } else {
            ModelError::Unknown
        })
}

fn usable(config: &Config, allowed: Option<&[String]>, alias: &str) -> bool {
    config.effective_models().contains_key(alias)
        && config.require_background(alias).is_ok()
        && model_allowed(config, allowed, alias)
}

/// Le point d'accès unique : le modèle pour un usage et un profil. Voir l'en-tête du module pour
/// l'ordre. `Err` seulement pour une surcharge explicite refusée.
pub async fn resolve_model_for(
    store: &Store,
    config: &Config,
    profiles: &neo_store::profiles::ProfileRegistry,
    q: &ModelQuery<'_>,
) -> Result<ModelChoice, ModelError> {
    let mut c = resolve_model_inner(store, config, profiles, q).await?;
    // Background work (titles, summaries, cron...) is not a routed turn: the routing alias
    // (`routing.auto`) stands for the model of its fallback tier there, never for the router.
    c.model = config.concrete_model(&c.model).to_owned();
    Ok(c)
}

async fn resolve_model_inner(
    store: &Store,
    config: &Config,
    profiles: &neo_store::profiles::ProfileRegistry,
    q: &ModelQuery<'_>,
) -> Result<ModelChoice, ModelError> {
    let choice = |model: String, source| ModelChoice {
        model,
        source,
        reasoning_effort: None,
    };
    // 1. La surcharge de l'objet.
    if let Some(want) = q.explicit.map(str::trim).filter(|m| !m.is_empty()) {
        return match declared_alias(config, want, q.explicit_provider) {
            Some(alias) if model_allowed(config, q.allowed, &alias) => {
                Ok(choice(alias, ModelSource::Explicit))
            }
            Some(_) => Err(ModelError::NotAllowed),
            None if q.explicit_raw_ok && q.allowed.is_none() => {
                Ok(choice(want.to_owned(), ModelSource::Explicit))
            }
            None if q.allowed.is_some() => Err(ModelError::NotAllowed),
            None => Err(ModelError::Unknown),
        };
    }
    // 2. Le créneau auxiliaire du profil.
    if let Some(slot_name) = slot_of_usage(q.usage) {
        let doc = store.profile_settings(q.profile).await.unwrap_or_default();
        let slot = doc
            .get("auxiliary")
            .and_then(|a| a.get(slot_name))
            .cloned()
            .unwrap_or(Value::Null);
        let r = resolve_slot(config, &slot, "");
        if r.source == AuxSource::Slot && usable(config, q.allowed, &r.model) {
            return Ok(ModelChoice {
                model: r.model,
                source: ModelSource::Slot,
                reasoning_effort: r.reasoning_effort,
            });
        }
    }
    // 3. routing.<usage>, puis routing.default (les usages câblés seulement).
    if let Some(a) = config
        .routing
        .get(q.usage)
        .filter(|a| usable(config, q.allowed, a))
    {
        return Ok(choice(a.to_owned(), ModelSource::Routing));
    }
    if q.usage != "default" && neo_store::config::ROUTING_WIRED.contains(&q.usage) {
        if let Some(a) = config
            .routing
            .default
            .as_deref()
            .filter(|a| usable(config, q.allowed, a))
        {
            return Ok(choice(a.to_owned(), ModelSource::RoutingDefault));
        }
    }
    // 4. Le modèle de l'objet.
    if let Some(o) = q.object.map(str::trim).filter(|m| !m.is_empty()) {
        if model_allowed(config, q.allowed, o) {
            return Ok(choice(o.to_owned(), ModelSource::Object));
        }
    }
    // 5. Le modèle par défaut du profil.
    if let Some(a) = profiles
        .get(q.profile)
        .ok()
        .and_then(|i| i.default_model)
        .and_then(|m| declared_alias(config, &m, None))
        .filter(|a| model_allowed(config, q.allowed, a))
    {
        return Ok(choice(
            a,
            if q.profile == neo_store::profile::DEFAULT_PROFILE {
                ModelSource::GlobalDefault
            } else {
                ModelSource::ProfileDefault
            },
        ));
    }
    // 6 et 7. Le défaut global (`default_model`, sinon `llm.model`).
    let global = config
        .resolve_model(None)
        .map_or_else(|_| config.llm.model.clone(), |m| m.name);
    if model_allowed(config, q.allowed, &global) {
        return Ok(choice(global, ModelSource::GlobalDefault));
    }
    // 8. Rien de permis plus haut : le premier modèle de la liste du profil.
    q.allowed
        .and_then(|l| {
            l.iter()
                .find(|a| config.effective_models().contains_key(*a))
        })
        .map(|a| choice(a.clone(), ModelSource::AllowedFirst))
        .ok_or(ModelError::NotAllowed)
}

/// Les modèles que la session `id` (de `profile`) peut utiliser : la liste GELÉE avec elle, sinon
/// celle que son profil donne maintenant. `None` : tous. Illisible : aucun (fermé).
pub async fn session_allowed(
    store: &Store,
    config: &Config,
    profiles: &neo_store::profiles::ProfileRegistry,
    id: &neo_store::SessionId,
    profile: &str,
) -> Option<Vec<String>> {
    use neo_core::profile_policy::EffectivePolicy;
    if let Ok(Some(json)) = store.session_policy(id).await {
        let frozen = match serde_json::from_str::<EffectivePolicy>(&json) {
            Ok(p) => p.allowed_models,
            Err(_) => Some(Vec::new()),
        };
        return neo_store::data_levels::restrict(config, profiles, profile, frozen);
    }
    profile_allowed(config, profiles, profile)
}

/// `model` for a call that sends what `profile` works on, as the data levels allow: `model` itself, else the
/// first model that may receive it; `None`: none may, and nothing is sent.
pub fn for_data(
    config: &Config,
    profiles: &neo_store::profiles::ProfileRegistry,
    profile: &str,
    model: String,
) -> Option<String> {
    match neo_store::data_levels::restrict(config, profiles, profile, None) {
        None => Some(model),
        Some(list) if model_allowed(config, Some(&list), &model) => Some(model),
        Some(list) => list.first().cloned(),
    }
}

/// Les modèles que le profil permet à un nouveau travail. `None` : tous ; erreur de lecture : aucun.
pub fn profile_allowed(
    config: &Config,
    profiles: &neo_store::profiles::ProfileRegistry,
    profile: &str,
) -> Option<Vec<String>> {
    let own = if profile == neo_store::profile::DEFAULT_PROFILE {
        None
    } else {
        match profiles.effective_policy(profile, config) {
            Ok(p) => p.allowed_models,
            Err(_) => Some(Vec::new()),
        }
    };
    // The levels of the data come on top of `models.allowed`: the stricter wins.
    neo_store::data_levels::restrict(config, profiles, profile, own)
}

/// Un créneau auxiliaire ne peut viser qu'un modèle permis au profil.
pub fn slot_permitted(config: &Config, slot: &SlotInput<'_>, allowed: Option<&[String]>) -> bool {
    match slot_target(config, slot) {
        Ok(Some(alias)) => model_allowed(config, allowed, &alias),
        // « auto » suit le modèle principal : permis par construction.
        Ok(None) => true,
        Err(_) => false,
    }
}

/// Le modèle d'un usage lié à une session (`title`, `compression`, `delegation`) : sa liste permise
/// est celle gelée avec elle, son modèle propre (`object`) passe après le routage. Sans routage ni
/// créneau, c'est `object` : le comportement d'avant le lot Modèles.
pub async fn model_for_session(
    store: &Store,
    config: &Config,
    usage: &str,
    session: &neo_store::SessionId,
    profile: &str,
    object: &str,
) -> ModelChoice {
    let profiles = neo_store::profiles::ProfileRegistry::new(config.data_dir.clone());
    let allowed = session_allowed(store, config, &profiles, session, profile).await;
    let q = ModelQuery {
        usage,
        profile,
        object: Some(object),
        allowed: allowed.as_deref(),
        ..ModelQuery::default()
    };
    // Sans surcharge explicite, seule une liste vide (profil refusé) peut échouer : le modèle de
    // l'objet reste alors le repli, la requête sera refusée par le routeur s'il n'est pas permis.
    resolve_model_for(store, config, &profiles, &q)
        .await
        .unwrap_or(ModelChoice {
            model: object.to_owned(),
            source: ModelSource::Object,
            reasoning_effort: None,
        })
}
