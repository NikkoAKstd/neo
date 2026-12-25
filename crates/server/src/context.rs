//! Compression automatique : ce que la boucle d'agent demande au serveur pour une session
//! (réglages `compression`, fenêtre du modèle, modèle du résumé = créneau auxiliaire `compression`).

use std::sync::Arc;

use neo_core::{ContextConfig, ContextResolver, SessionSnapshot};
use neo_store::config::Config;
use neo_store::{SessionId, Store};

use crate::aux_model::model_for_session;

pub struct ServerContext {
    pub store: Store,
    pub config: Arc<Config>,
}

#[async_trait::async_trait]
impl ContextResolver for ServerContext {
    async fn resolve(&self, snap: &SessionSnapshot) -> Option<ContextConfig> {
        let c = &self.config;
        if !c.compression.enabled {
            return None;
        }
        let meta = c.model_meta(&snap.model);
        let profile = self
            .store
            .get_session(&SessionId(snap.id.clone()))
            .await
            .map_or_else(|_| "default".to_owned(), |r| r.profile);
        let aux = model_for_session(
            &self.store,
            c,
            "compression",
            &SessionId(snap.id.clone()),
            &profile,
            &snap.model,
        )
        .await;
        Some(ContextConfig {
            settings: c.compression,
            window: meta.context_window,
            max_output: meta.max_output_tokens,
            summary_model: aux.model,
        })
    }
}

/// Ligne de journal d'une compression automatique : nombres et classes fixes, jamais de contenu.
pub fn observer(log: crate::log::Logger) -> neo_core::CompactionObserver {
    Arc::new(move |n| {
        match n {
        neo_core::CompactionNote::Done {
            session,
            removed,
            before_tokens,
            after_tokens,
        } => log.info(&format!(
            "compression done session={session} removed={removed} tokens={before_tokens}->{after_tokens}"
        )),
        neo_core::CompactionNote::Failed {
            session,
            class,
            cause,
        } => {
            let cause = cause
                .as_ref()
                .map_or(String::new(), |c| format!(" cause={c}"));
            log.warn(&format!(
                "compression failed session={session} class={class}{cause}"
            ))
        }
        neo_core::CompactionNote::Pruned {
            session,
            results,
            before_tokens,
            after_tokens,
        } => log.info(&format!(
            "old tool results removed session={session} results={results} tokens={before_tokens}->{after_tokens}"
        )),
    }
    })
}
