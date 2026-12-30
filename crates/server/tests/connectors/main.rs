//! neo with the services and the programs it talks to: Slack, Teams, and the clients of its API.
//!
//! The same scenarios run twice. `contract`: against a stand-in that refuses what the provider documents as refused; on
//! every change. `live`: against the real service, in a place made for tests, when it is asked for and the credentials
//! are there; never otherwise. In between, a relay passes everything on, notes the ids of the calls, and causes what
//! nobody can order from a provider: a cut, a repeated event, a limit.
//!
//! How to set up the places and the credentials: `docs/contributing/connector-tests.md`.
#![cfg(unix)]

#[path = "../support/microsoft.rs"]
mod microsoft;
#[path = "../support/mod.rs"]
mod support;

mod bench;
mod programs;
mod slack;
mod slack_double;
mod teams;
mod teams_double;

mod contract {
    #[tokio::test(flavor = "multi_thread")]
    async fn slack() {
        crate::slack::contract(false).await;
    }

    /// The path a person takes in a live run, with the stand-in in their place.
    #[tokio::test(flavor = "multi_thread")]
    async fn slack_by_hand() {
        crate::slack::contract(true).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn teams() {
        crate::teams::contract().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs the clients: scripts/openai-clients/README.md"]
    async fn programs() {
        crate::programs::contract().await;
    }
}

mod live {
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "real Slack: docs/contributing/connector-tests.md"]
    async fn slack() {
        crate::slack::live().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "real Teams: docs/contributing/connector-tests.md"]
    async fn teams() {
        crate::teams::live().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "a real model: docs/contributing/connector-tests.md"]
    async fn programs() {
        crate::programs::live().await;
    }
}
