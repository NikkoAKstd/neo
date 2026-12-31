//! Haute disponibilité sur PostgreSQL : un seul serveur actif à la fois.
//!
//! Plusieurs serveurs partagent la base, mais le serveur garde en mémoire l'état des tours en cours
//! (flux, approbations, planificateurs) : deux actifs ensemble lanceraient deux fois les tâches
//! planifiées. Chacun demande donc, au démarrage, le verrou consultatif [`LEADER_LOCK`] sur une
//! connexion qui lui est réservée. Celui qui l'obtient est le leader et démarre ; les autres
//! attendent en *standby*, dans la file du verrou. Il est lâché par PostgreSQL quand la connexion du
//! leader tombe (arrêt, plantage, coupure) : un standby le prend alors et démarre à son tour.
//!
//! Le leader vérifie sa connexion toutes les [`PING_EVERY`] ; s'il la perd il doit s'arrêter
//! aussitôt ([`Leadership::lost`]), avant que PostgreSQL ne constate la coupure et ne rende le verrou
//! (la connexion règle des keepalives TCP plus lents que ce délai), pour qu'il n'y ait jamais deux
//! actifs.

use crate::sql::pg::{PgTarget, LEADER_LOCK};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;
use tokio_postgres::error::SqlState;

/// Le délai entre deux vérifications de la connexion du leader.
pub const PING_EVERY: Duration = Duration::from_secs(5);
/// Le temps laissé à une vérification.
const PING_TIMEOUT: Duration = Duration::from_secs(5);
/// Le délai avant de réessayer quand la base ne répond pas.
pub const RETRY_EVERY: Duration = Duration::from_secs(3);
/// Le temps passé dans la file du verrou avant de s'y remettre : une requête qui attend sans fin empêcherait PostgreSQL
/// de nettoyer ses tables.
const QUEUE_FOR: Duration = Duration::from_secs(30);

/// The PostgreSQL process of the connection that holds the lock of this server; 0 when it never took it (the CLI, a
/// server alone on its database).
static LEADER_PID: AtomicI32 = AtomicI32::new(0);

/// Refuses a new connection to a server that was active and has lost the lock: another one may write by now.
pub(crate) async fn still_active(client: &tokio_postgres::Client) -> Result<(), String> {
    let pid = LEADER_PID.load(Ordering::SeqCst);
    if pid == 0 {
        return Ok(());
    }
    let held = "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND granted \
                AND pid = $1 AND (classid::bigint << 32) | objid::bigint = $2 AND objsubid = 1)";
    let row = client.query_one(held, &[&pid, &LEADER_LOCK]).await;
    match row.map_err(|e| e.to_string())?.get(0) {
        true => Ok(()),
        false => Err("this server is not the active one any more".to_owned()),
    }
}

/// Le verrou du serveur actif, tenu tant que cette valeur vit.
pub struct Leadership {
    client: tokio_postgres::Client,
    /// La tâche de la connexion : terminée = connexion fermée, verrou rendu par PostgreSQL.
    closed: tokio::task::JoinHandle<()>,
}

impl Leadership {
    /// Attend de devenir le leader. `waiting` est appelé quand la main est refusée (un autre serveur
    /// est actif) ou impossible à prendre (base injoignable), avec la raison.
    ///
    /// Un standby se met dans la file d'attente du verrou : PostgreSQL le donne dans l'ordre
    /// d'arrivée, dès que l'actif s'arrête. Après une mise à jour, le nouveau serveur qui attend passe
    /// donc avant l'ancien qui redémarre.
    pub async fn acquire(url: &str, mut waiting: impl FnMut(&str)) -> Result<Leadership, String> {
        let target = PgTarget::parse(url)?;
        loop {
            match Self::queue(&target, &mut waiting).await {
                Ok(l) => return Ok(l),
                Err(e) => waiting(&e),
            }
            tokio::time::sleep(RETRY_EVERY).await;
        }
    }

    async fn queue(
        target: &PgTarget,
        waiting: &mut impl FnMut(&str),
    ) -> Result<Leadership, String> {
        let (client, closed) = target.connect_watched().await?;
        // PostgreSQL rend le verrou quand il voit la connexion morte : ses keepalives (≈ 60 s)
        // sont bien plus lents que la vérification du leader (≈ 10 s), qui s'arrête avant.
        client
            .batch_execute(&format!(
                "SET tcp_keepalives_idle = 30; SET tcp_keepalives_interval = 10; \
                 SET tcp_keepalives_count = 3; SET lock_timeout = {}",
                QUEUE_FOR.as_millis()
            ))
            .await
            .map_err(|e| format!("PostgreSQL: {e}"))?;
        let got: bool = client
            .query_one(&format!("SELECT pg_try_advisory_lock({LEADER_LOCK})"), &[])
            .await
            .map_err(|e| format!("PostgreSQL: {e}"))?
            .get(0);
        if got {
            return Leadership::held(client, closed).await;
        }
        waiting("another server is active");
        loop {
            let lock = format!("SELECT pg_advisory_lock({LEADER_LOCK})");
            // Le délai de PostgreSQL ne revient pas si le réseau est coupé : le nôtre, plus long, si.
            let turn = tokio::time::timeout(QUEUE_FOR + PING_TIMEOUT, client.batch_execute(&lock));
            match turn.await {
                Ok(Ok(())) => return Leadership::held(client, closed).await,
                Ok(Err(e)) if e.code() == Some(&SqlState::LOCK_NOT_AVAILABLE) => {}
                Ok(Err(e)) => return Err(format!("PostgreSQL: {e}")),
                Err(_) => return Err("PostgreSQL: the connection stopped answering".to_owned()),
            }
        }
    }

    async fn held(
        client: tokio_postgres::Client,
        closed: tokio::task::JoinHandle<()>,
    ) -> Result<Leadership, String> {
        let row = client.query_one("SELECT pg_backend_pid()", &[]).await;
        let pid: i32 = row.map_err(|e| format!("PostgreSQL: {e}"))?.get(0);
        LEADER_PID.store(pid, Ordering::SeqCst);
        Ok(Leadership { client, closed })
    }

    /// Rend la main quand le verrou n'est plus sûr : la connexion se ferme (aussitôt : PostgreSQL
    /// rend le verrou au même moment), ou une vérification échoue ou dépasse son délai (coupure
    /// réseau que PostgreSQL ne constatera qu'après ses keepalives). L'appelant doit alors arrêter
    /// le serveur sans attendre.
    pub async fn lost(mut self) -> String {
        let pings = async {
            loop {
                tokio::time::sleep(PING_EVERY).await;
                match tokio::time::timeout(PING_TIMEOUT, self.client.simple_query("SELECT 1")).await
                {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => return format!("the leader connection failed: {e}"),
                    Err(_) => return "the leader connection stopped answering".to_owned(),
                }
            }
        };
        tokio::select! {
            _ = &mut self.closed => "the leader connection closed".to_owned(),
            why = pings => why,
        }
    }
}
