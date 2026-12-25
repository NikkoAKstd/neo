//! Fournisseur de mémoire externe « HTTP JSON » : un service que l'HUMAIN déclare
//! (`memory.provider: http`, `memory.http.*`, au plancher de l'outil `config`).
//!
//! Protocole (propre à neo ; le client RetainDB d'upstream est un SDK de fournisseur, pas
//! repris) :
//! - `POST {url}/recall {"query","session_id","limit"}` -> `{"results":[{"text":…} | "texte", …]}` ;
//! - `POST {url}/retain {"session_id","user","assistant"}` (seulement avec `sync_turns`) -> 2xx.
//!
//! Sécurité : https seulement ; l'hôte déclaré est le SEUL joignable (politique SSRF de
//! `web_fetch` : adresses publiques, résolution unique épinglée, aucune redirection suivie) ; la clé
//! part en `Authorization: Bearer`, lue par NOM de variable d'environnement, jamais dans un
//! journal, une erreur ou le corps ; les textes envoyés passent par l'expurgation des secrets
//! (`redact_derived`) et sont bornés ; la réponse est bornée (64 Kio) et son contenu est une
//! DONNÉE non fiable (le gestionnaire la filtre et la clôture).

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use neo_extensions::memory::MemoryProvider;
use neo_store::config::read_secret;
use neo_store::service_config::MemoryHttp;
use neo_tools::daemon::web::fetch::{post_json_with, Policy, Resolver, SystemResolver};
use serde_json::{json, Value};

const MAX_ANSWER: usize = 64 * 1024;
/// Texte envoyé au plus (caractères), requête ou tour.
const MAX_SENT_CHARS: usize = 4000;

pub struct HttpMemoryProvider {
    base: String,
    api_key_env: String,
    home: PathBuf,
    timeout_s: u64,
    max_results: usize,
    sync_turns: bool,
    https_only: bool,
    policy: Policy,
    resolver: Arc<dyn Resolver>,
}

fn clip(s: &str) -> String {
    crate::agent_tools::redact::redact_derived(s)
        .chars()
        .take(MAX_SENT_CHARS)
        .collect()
}

impl HttpMemoryProvider {
    /// Le fournisseur de production d'une config validée.
    pub fn from_config(c: &MemoryHttp, home: &std::path::Path) -> Option<HttpMemoryProvider> {
        let host = c.host()?;
        Some(HttpMemoryProvider {
            base: c.url.trim_end_matches('/').to_owned(),
            api_key_env: c.api_key_env.clone(),
            home: home.to_path_buf(),
            timeout_s: c.timeout_s,
            max_results: c.max_results,
            sync_turns: c.sync_turns,
            https_only: true,
            policy: Policy::strict_for_hosts(vec![host]),
            resolver: Arc::new(SystemResolver),
        })
    }

    /// Politique et résolveur donnés, http permis (tests avec un serveur local ; jamais en
    /// production).
    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub fn for_tests(
        base: &str,
        api_key_env: &str,
        home: &std::path::Path,
        max_results: usize,
        sync_turns: bool,
        policy: Policy,
        resolver: Arc<dyn Resolver>,
    ) -> HttpMemoryProvider {
        HttpMemoryProvider {
            base: base.trim_end_matches('/').to_owned(),
            api_key_env: api_key_env.to_owned(),
            home: home.to_path_buf(),
            timeout_s: 5,
            max_results,
            sync_turns,
            https_only: false,
            policy,
            resolver,
        }
    }

    fn key(&self) -> Option<String> {
        (!self.api_key_env.is_empty())
            .then(|| read_secret(&self.home, &self.api_key_env))
            .flatten()
    }

    async fn post(&self, path: &str, body: Value) -> Result<String, String> {
        let mut headers = Vec::new();
        if !self.api_key_env.is_empty() {
            // Une clé déclarée mais absente : pas d'envoi sans elle (le service refuserait).
            let k = self.key().ok_or("the API key variable is not set")?;
            headers.push(("authorization".to_owned(), format!("Bearer {k}")));
        }
        let out = post_json_with(
            &format!("{}/{path}", self.base),
            &headers,
            body.to_string(),
            self.timeout_s,
            MAX_ANSWER,
            self.https_only,
            &self.policy,
            self.resolver.as_ref(),
        )
        .await
        // Le texte d'erreur du client ne porte ni l'adresse ni les en-têtes.
        .map_err(|e| e.chars().take(120).collect::<String>())?;
        if !(200..300).contains(&out.status) {
            return Err(format!("the memory service answered HTTP {}", out.status));
        }
        Ok(out.body)
    }
}

#[async_trait]
impl MemoryProvider for HttpMemoryProvider {
    fn name(&self) -> &str {
        "http"
    }

    fn is_available(&self) -> bool {
        !self.base.is_empty()
    }

    fn unavailable_reason(&self) -> String {
        "memory.http.url is not set".into()
    }

    async fn prefetch(&self, query: &str, session_id: &str) -> Result<Vec<String>, String> {
        let body = json!({
            "query": clip(query),
            "session_id": session_id,
            "limit": self.max_results,
        });
        let text = self.post("recall", body).await?;
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| "the memory service answered something that is not JSON".to_string())?;
        let items = v
            .get("results")
            .and_then(Value::as_array)
            .ok_or("the memory service answer has no `results` list")?;
        Ok(items
            .iter()
            .filter_map(|it| match it {
                Value::String(s) => Some(s.clone()),
                Value::Object(o) => o.get("text").and_then(Value::as_str).map(str::to_owned),
                _ => None,
            })
            .take(self.max_results)
            .collect())
    }

    async fn sync_turn(&self, user: &str, assistant: &str, session_id: &str) -> Result<(), String> {
        if !self.sync_turns {
            return Ok(());
        }
        let body = json!({
            "session_id": session_id,
            "user": clip(user),
            "assistant": clip(assistant),
        });
        self.post("retain", body).await.map(|_| ())
    }
}
