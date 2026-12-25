//! Le modèle d'un usage qui exige un CHOIX EXPLICITE : `vision`, `image` et `web_extract`
//! n'ont jamais de modèle par défaut (un coût caché, ou un modèle qui ne sait pas faire). Seuls
//! comptent le créneau du profil et `routing.<usage>` ; `routing.default`, le modèle de la session
//! et les défauts ne déclenchent rien. Le modèle doit être PERMIS au profil de la session
//! (`models.allowed`), comme pour tout usage.

use std::sync::Arc;

use neo_store::config::Config;
use neo_store::{Spent, Store};
use neo_tools::image_api::Billed;

use super::AgentLink;
use crate::aux_model::{self, ModelQuery, ModelSource};

/// Le modèle choisi et les modèles que la session peut utiliser (pour l'appel au routeur).
pub struct UsageModel {
    pub alias: String,
    pub allowed: Option<Vec<String>>,
}

/// Le modèle du créneau ou de `routing.<usage>` pour la session `session` ; `None` si aucun n'est
/// réglé (ou s'il n'est pas permis au profil).
pub async fn explicit_model(
    store: &Store,
    config: &Arc<Config>,
    link: &AgentLink,
    session: &str,
    usage: &str,
) -> Option<UsageModel> {
    let layer = link.layer()?;
    let rec = store
        .get_session(&neo_store::SessionId(session.to_owned()))
        .await
        .ok()?;
    let allowed =
        aux_model::session_allowed(store, config, &layer.profiles, &rec.id, &rec.profile).await;
    let q = ModelQuery {
        usage,
        profile: &rec.profile,
        allowed: allowed.as_deref(),
        ..ModelQuery::default()
    };
    let choice = aux_model::resolve_model_for(store, config, &layer.profiles, &q)
        .await
        .ok()?;
    matches!(choice.source, ModelSource::Slot | ModelSource::Routing).then_some(UsageModel {
        alias: choice.model,
        allowed,
    })
}

/// Porte une génération aux registres de coûts (session, jour, login). Un échec d'écriture est
/// journalisé et ne fait pas perdre le fichier déjà payé.
pub async fn record_media(store: &Store, session: &str, alias: &str, billed: Billed) {
    let id = neo_store::SessionId(session.to_owned());
    let spent = Spent::new(billed.input, billed.output, billed.cost_nusd);
    if let Err(e) = store.record_media_usage(&id, alias, spent).await {
        eprintln!("neo-server: WARNING media usage not recorded: {e}");
    }
}

/// Vrai quand le modèle déclaré `alias` lit les images (`supports_vision: true`) chez un provider d'un
/// type pris en charge (le client traduit les parties multiples vers chaque format de fil).
pub fn can_see(config: &Config, alias: &str) -> bool {
    let models = config.effective_models();
    let providers = config.effective_providers();
    models.get(alias).is_some_and(|m| {
        m.supports_vision == Some(true)
            && providers
                .get(&m.provider)
                .is_some_and(|p| neo_store::config::PROVIDER_KINDS.contains(&p.kind.as_str()))
    })
}
