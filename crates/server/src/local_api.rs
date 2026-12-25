//! Les routes de l'API, sans port ni compte : `neo mcp serve` les appelle dans son propre processus quand aucune
//! adresse de serveur n'est donnée. Il répond ainsi exactement ce que répond un serveur distant, par le même code.
//!
//! La personne qui lance `neo` lit et écrit déjà tout le dossier de données : cet accès n'ouvre rien de plus. Son jeton est tiré
//! au démarrage, ne quitte pas la mémoire du processus et désigne un login qu'aucune connexion ne peut porter.

use axum::body::{to_bytes, Body};
use axum::http::{header, request::Builder, Request};
use axum::Router;
use serde_json::Value;
use tower::ServiceExt;

use crate::app::AppState;

const BODY_MAX: usize = 32 * 1024 * 1024;

pub struct LocalApi {
    router: Router,
    token: String,
}

impl LocalApi {
    pub fn new(state: AppState) -> Result<LocalApi, String> {
        let token = state.auth.tokens.open_local().map_err(|e| e.to_string())?;
        Ok(LocalApi {
            router: crate::app::unlogged_router(state),
            token,
        })
    }

    /// La réponse de `GET path` (requête comprise) ; `Err` : son `detail`, sinon le code HTTP.
    pub async fn get(&self, path: &str) -> Result<Value, String> {
        self.send(Request::get(path), Body::empty()).await
    }

    /// La réponse de `POST path`.
    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        let req = Request::post(path).header(header::CONTENT_TYPE, "application/json");
        self.send(req, Body::from(body.to_string())).await
    }

    async fn send(&self, req: Builder, body: Body) -> Result<Value, String> {
        let req = req
            .header(header::AUTHORIZATION, format!("Bearer {}", self.token))
            .body(body)
            .map_err(|e| e.to_string())?;
        let res = match self.router.clone().oneshot(req).await {
            Ok(r) => r,
            Err(e) => match e {},
        };
        let status = res.status();
        let body = to_bytes(res.into_body(), BODY_MAX)
            .await
            .map_err(|_| "the answer is too long".to_owned())?;
        let v: Option<Value> = serde_json::from_slice(&body).ok();
        if status.is_success() {
            return v.ok_or_else(|| "the answer is not JSON".to_owned());
        }
        Err(v
            .and_then(|v| v["detail"].as_str().map(str::to_owned))
            .unwrap_or_else(|| format!("HTTP {}", status.as_u16())))
    }
}

#[cfg(test)]
mod tests {
    use crate::auth::{TokenService, LOCAL_LOGIN};

    #[tokio::test]
    async fn the_token_of_this_process_is_nobody_else_s() {
        let dir = tempfile::tempdir().unwrap();
        let store = neo_store::Store::open(&dir.path().join("t.db")).unwrap();
        let (here, other) = (TokenService::new(store.clone()), TokenService::new(store));
        let token = here.open_local().unwrap();
        assert!(here.is_local(&token));
        assert!(!here.is_local("") && !here.is_local(&token[1..]));
        assert!(!other.is_local(&token));
        assert!(other.verify_access(&token, 0).await.is_err());
        // One by process, and no sign-in can carry its login.
        assert!(here.open_local().is_err());
        assert!(here.issue(LOCAL_LOGIN, 0).await.is_err());
    }
}
