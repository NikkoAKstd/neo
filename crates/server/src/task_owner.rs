//! On whose behalf a task works (scheduled tasks, Kanban, work delegated by Oracle), in `enterprise` mode.
//!
//! A task has an owner or belongs to the team. The conversation a run opens takes the task's owner
//! (`sessions.owner`), so the owner's role, daily limit, memory, approval cards and closed account apply to it like
//! to any conversation of theirs. This module holds the rules of who becomes the owner, who may change it and who
//! reads what the task produces. In `personal` mode no task has an owner and nothing here restricts anything.

use std::sync::Arc;

use neo_store::config::Role;
use neo_store::{CronJob, SessionId, RESULTS_OWNER, RESULTS_TEAM};

use crate::auth::LOCAL_LOGIN;
use crate::governance::Governance;
use crate::methods::SessionLayer;

/// `owner` of a request that asks for a task of the team.
pub const TEAM: &str = "team";

/// Why a change of ownership is refused: a sentence shown to the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

fn refused(m: &str) -> Refused {
    Refused(m.to_owned())
}

fn same(a: Option<&str>, b: &str) -> bool {
    a.is_some_and(|a| a.eq_ignore_ascii_case(b))
}

/// The person behind `login`: the command run on the server itself has no identity of its own.
pub fn person(login: &str) -> Option<&str> {
    Some(login).filter(|l| !l.is_empty() && *l != LOCAL_LOGIN)
}

/// Who owns a task `login` creates, `asked` being the `owner` of the request. `Ok(None)`: a task of the team.
pub fn owner_of_new(
    enterprise: bool,
    login: Option<&str>,
    role: Role,
    asked: Option<&str>,
) -> Result<Option<String>, Refused> {
    let Some(login) = login.and_then(person).filter(|_| enterprise) else {
        return Ok(None);
    };
    match asked.map(str::trim).filter(|a| !a.is_empty()) {
        None => Ok(Some(login.to_owned())),
        Some(TEAM) if role == Role::Admin => Ok(None),
        Some(TEAM) => Err(refused("only an administrator creates a task for the team")),
        Some(a) if a.eq_ignore_ascii_case(login) || a == "me" => Ok(Some(login.to_owned())),
        Some(_) => Err(refused(
            "a task is created for yourself or for the team: hand it over afterwards",
        )),
    }
}

/// `results` of a request: who may read them.
pub fn results_of(asked: Option<&str>) -> Result<Option<String>, Refused> {
    match asked.map(str::trim).filter(|a| !a.is_empty()) {
        None => Ok(None),
        Some(r) if r == RESULTS_OWNER || r == RESULTS_TEAM => Ok(Some(r.to_owned())),
        Some(_) => Err(refused("`results` is `owner` or `team`")),
    }
}

/// Who owns a task after `login` changed what it does (its instructions, its model, where it reports). `Some`: it
/// changes hands. A task never runs with the accounts of someone whose instructions another person rewrote, and only
/// an administrator changes a task of the team without it becoming theirs.
pub fn owner_after_edit(
    enterprise: bool,
    login: Option<&str>,
    role: Role,
    owner: Option<&str>,
) -> Option<String> {
    let login = login.and_then(person).filter(|_| enterprise)?;
    match owner {
        Some(o) if o.eq_ignore_ascii_case(login) => None,
        None if role == Role::Admin => None,
        _ => Some(login.to_owned()),
    }
}

/// Whether `login` may start or resume a task, which spends what its owner has.
pub fn may_start(enterprise: bool, login: &str, role: Role, owner: Option<&str>) -> bool {
    !enterprise
        || role == Role::Admin
        || person(login).is_none()
        || owner.is_none_or(|o| o.eq_ignore_ascii_case(login))
}

/// The person behind a request or an agent's call, and what they may do with a task.
#[derive(Debug, Clone)]
pub struct Asker {
    /// `None`: nobody in particular (the team, or `personal` mode).
    pub login: Option<String>,
    pub role: Role,
    enterprise: bool,
    isolation: bool,
}

impl Asker {
    pub fn nobody() -> Asker {
        Asker {
            login: None,
            role: Role::Operator,
            enterprise: false,
            isolation: false,
        }
    }

    pub(crate) async fn of(layer: &SessionLayer, session: &str) -> Asker {
        let login = layer.acting_login(session).await;
        let role = match &login {
            Some(l) => layer.role_of(l).await,
            None => Role::Operator,
        };
        Asker::with(layer.governance.get().map(Arc::as_ref), login, role)
    }

    /// The person signed in as `login`.
    pub async fn signed_in(gov: &Governance, login: &str) -> Asker {
        let role = gov.role(login).await;
        Asker::with(Some(gov), person(login).map(str::to_owned), role)
    }

    fn with(gov: Option<&Governance>, login: Option<String>, role: Role) -> Asker {
        Asker {
            login,
            role,
            enterprise: gov.is_some_and(|g| g.enterprise()),
            isolation: gov.is_some_and(|g| g.isolation()),
        }
    }

    /// Whether they may read what the task produced.
    pub fn may_read_results(&self, owner: Option<&str>, results: &str) -> bool {
        may_read(
            self.isolation,
            self.login.as_deref().unwrap_or(""),
            self.role,
            owner,
            results,
        )
    }

    /// Whether they may start it (which spends what its owner has).
    pub fn may_start_task(&self, owner: Option<&str>) -> bool {
        match &self.login {
            Some(l) => may_start(self.enterprise, l, self.role, owner),
            // The agent of a team conversation starts team tasks only.
            None => !self.enterprise || owner.is_none(),
        }
    }

    /// The new owner when they change what a task owned by `owner` does.
    pub fn takes_task(&self, owner: Option<&str>) -> Option<String> {
        owner_after_edit(self.enterprise, self.login.as_deref(), self.role, owner)
    }

    pub fn may_read(&self, job: &CronJob) -> bool {
        self.may_read_results(job.owner.as_deref(), &job.results)
    }

    pub fn may_start(&self, job: &CronJob) -> Result<(), String> {
        match self.may_start_task(job.owner.as_deref()) {
            true => Ok(()),
            false => Err("only the owner of this job, or an administrator, starts it".into()),
        }
    }

    pub fn takes(&self, job: &CronJob) -> Option<String> {
        self.takes_task(job.owner.as_deref())
    }

    /// What they may do about the ownership of a task, for the interface: `mine`, `offered` to them, `manage` it
    /// (its owner or an administrator).
    pub fn describe(&self, owner: Option<&str>, pending: Option<&str>, v: &mut serde_json::Value) {
        let me = self.login.as_deref();
        let is_me =
            |o: Option<&str>| me.is_some_and(|m| o.is_some_and(|o| o.eq_ignore_ascii_case(m)));
        let admin = self.role == Role::Admin;
        v["mine"] = is_me(owner).into();
        v["offered"] = is_me(pending).into();
        v["manage"] = (admin || is_me(owner)).into();
        v["administers"] = admin.into();
    }

    /// The description of a job without what only its results say.
    pub fn redacted(&self, job: &CronJob, mut shown: serde_json::Value) -> serde_json::Value {
        if !self.may_read(job) {
            if let Some(o) = shown.as_object_mut() {
                o.remove("last_error");
            }
        }
        shown
    }
}

/// What a request about ownership comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The task is `owner`'s from now on (`None`: the team's).
    Assign {
        owner: Option<String>,
        results: Option<String>,
    },
    /// Offered to someone, who has to accept.
    Offer(String),
    /// The offer is declined or withdrawn.
    Withdraw,
}

/// The current state of a task, as far as ownership goes.
#[derive(Debug, Clone, Copy)]
pub struct Held<'a> {
    pub owner: Option<&'a str>,
    pub pending: Option<&'a str>,
}

/// `POST …/owner`: `to` is `me`, `team` or a login; `results` alone changes who reads.
pub fn decide(
    login: &str,
    role: Role,
    held: Held<'_>,
    to: Option<&str>,
    results: Option<&str>,
) -> Result<Change, Refused> {
    let results = results_of(results)?;
    let admin = role == Role::Admin;
    let owns = same(held.owner, login);
    let to = to.map(str::trim).filter(|t| !t.is_empty());
    match to {
        None => {
            if results.is_none() {
                return Err(refused("say the new `owner` or who reads the `results`"));
            }
            if !owns {
                return Err(refused("only its owner chooses who reads the results"));
            }
            Ok(Change::Assign {
                owner: held.owner.map(str::to_owned),
                results,
            })
        }
        Some(TEAM) if admin => Ok(Change::Assign {
            owner: None,
            results,
        }),
        Some(TEAM) => Err(refused("only an administrator gives a task to the team")),
        Some(t) if t == "me" || t.eq_ignore_ascii_case(login) => {
            if !(admin || owns) || person(login).is_none() {
                return Err(refused("only an administrator takes a task over"));
            }
            Ok(Change::Assign {
                owner: Some(login.to_owned()),
                results,
            })
        }
        Some(t) => {
            if !(admin || owns) {
                return Err(refused(
                    "only its owner or an administrator hands a task over",
                ));
            }
            if person(t).is_none() {
                return Err(refused("this login cannot own a task"));
            }
            Ok(Change::Offer(t.to_owned()))
        }
    }
}

/// `POST …/owner/accept`: the person offered a task takes it or not.
pub fn answer(login: &str, role: Role, held: Held<'_>, accept: bool) -> Result<Change, Refused> {
    let offered = same(held.pending, login);
    if accept {
        return match held.pending {
            Some(_) if offered => Ok(Change::Assign {
                owner: Some(login.to_owned()),
                results: None,
            }),
            _ => Err(refused("this task was not offered to you")),
        };
    }
    if held.pending.is_some() && (offered || role == Role::Admin || same(held.owner, login)) {
        Ok(Change::Withdraw)
    } else {
        Err(refused("there is no offer to withdraw"))
    }
}

/// Why the tasks of `owner` cannot run any more; `None`: they can.
pub async fn cannot_work(gov: &Governance, owner: &str) -> Option<&'static str> {
    if !gov.may_enter(owner).await {
        return Some("the account of its owner is closed");
    }
    if gov.role(owner).await == Role::Reader {
        return Some("its owner may only read");
    }
    None
}

/// Whether `login` may read what a task produced.
pub fn may_read(
    isolation: bool,
    login: &str,
    role: Role,
    owner: Option<&str>,
    results: &str,
) -> bool {
    !isolation
        || role == Role::Admin
        || results == RESULTS_TEAM
        || owner.is_none_or(|o| o.eq_ignore_ascii_case(login))
}

/// The key of a queued message's author: a session id never holds a space.
fn queued_key(stored: &str) -> String {
    format!("queued {stored}")
}

impl Governance {
    /// The change a `…/owner` (or `…/owner/accept`, `answering`) body asks of a task held as `held`. Someone a task is
    /// offered to must be able to work.
    pub(crate) async fn change_of_owner(
        &self,
        login: Option<&str>,
        role: Role,
        held: Held<'_>,
        body: &serde_json::Map<String, serde_json::Value>,
        answering: bool,
    ) -> Result<Change, Refused> {
        if !self.enterprise() {
            return Err(refused("tasks have owners in `enterprise` mode only"));
        }
        let text = |k: &str| body.get(k).and_then(serde_json::Value::as_str);
        let login = login.unwrap_or(LOCAL_LOGIN);
        let change = match answering {
            true => {
                let accept = body.get("accept").and_then(serde_json::Value::as_bool);
                let accept = accept.ok_or_else(|| refused("`accept` is true or false"))?;
                answer(login, role, held, accept)?
            }
            false => decide(login, role, held, text("owner"), text("results"))?,
        };
        let new_owner = match &change {
            Change::Offer(to) => Some(to),
            Change::Assign { owner, .. } => owner.as_ref(),
            Change::Withdraw => None,
        };
        if let Some(o) = new_owner {
            // An offer to a login nobody has seen would wait for nobody.
            if !matches!(self.known(o).await, Some(true)) {
                return Err(refused("nobody with this login has signed in yet"));
            }
            if cannot_work(self, o).await.is_some() {
                return Err(refused("this person cannot run tasks"));
            }
        }
        Ok(change)
    }
}

impl SessionLayer {
    /// Notes who asked for the turn that starts in `stored` (`None`: nobody, the server's own turns).
    pub(crate) fn set_turn_actor(&self, stored: &str, login: Option<&str>) {
        let mut actors = self.turn_actors.lock().unwrap_or_else(|p| p.into_inner());
        match login.and_then(person) {
            Some(l) => actors.insert(stored.to_owned(), l.to_owned()),
            None => actors.remove(stored),
        };
    }

    /// Notes who queued a message behind the running turn: theirs is the turn that plays it, not the running one.
    pub(crate) fn set_queued_actor(&self, stored: &str, login: &str) {
        self.set_turn_actor(&queued_key(stored), Some(login));
    }

    /// Who queued the message that waits (empty: nobody known).
    pub(crate) fn queued_login(&self, stored: &str) -> String {
        let actors = self.turn_actors.lock().unwrap_or_else(|p| p.into_inner());
        actors.get(&queued_key(stored)).cloned().unwrap_or_default()
    }

    /// The queued message is about to be played: its author becomes the one who asks.
    pub(crate) fn play_queued_actor(&self, stored: &str) {
        let mut actors = self.turn_actors.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(l) = actors.remove(&queued_key(stored)) {
            actors.insert(stored.to_owned(), l);
        }
    }

    /// The person a task made by the agent of `session` (runtime or stored id) is for: whoever asked for the turn,
    /// else the owner of the conversation. `None`: the team.
    pub(crate) async fn acting_login(&self, session: &str) -> Option<String> {
        if !self.root_config().deployment.mode.is_enterprise() {
            return None;
        }
        let stored = self
            .registry
            .get_runtime(session)
            .map_or_else(|| session.to_owned(), |s| s.stored_id);
        let asked = self
            .turn_actors
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&stored)
            .cloned();
        match asked {
            Some(l) => Some(l),
            None => {
                let owner = self.store.session_owner(&SessionId(stored)).await.ok()??;
                person(&owner).map(str::to_owned)
            }
        }
    }

    /// The role of `login`, `Operator` when nothing is known.
    pub(crate) async fn role_of(&self, login: &str) -> Role {
        match self.governance.get() {
            Some(g) => g.role(login).await,
            None => Role::Operator,
        }
    }

    /// Pauses the scheduled tasks and blocks the Kanban tasks whose owner may not work any more, and tells.
    pub async fn stop_orphaned_tasks(self: &Arc<Self>) {
        let Some(gov) = self.governance.get().cloned() else {
            return;
        };
        if !gov.enterprise() {
            return;
        }
        let now = chrono::Utc::now().timestamp_millis();
        for job in self.store.list_jobs().await.unwrap_or_default() {
            let Some(owner) = job.owner.as_deref().filter(|_| job.enabled) else {
                continue;
            };
            let Some(why) = cannot_work(&gov, owner).await else {
                continue;
            };
            if self.store.set_enabled(&job.id, false, now).await.is_err() {
                continue;
            }
            gov.audit(
                "system",
                "task.paused",
                &job.id,
                "ok",
                serde_json::json!({"owner": owner, "why": why}),
            );
            self.notify_webhook(
                "task.paused",
                serde_json::json!({"name": job.name, "status": "paused"}),
                None,
            );
        }
        let owners: std::collections::BTreeSet<String> = self
            .store
            .users_list()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|u| u.login)
            .collect();
        for owner in owners {
            let Some(why) = cannot_work(&gov, &owner).await else {
                continue;
            };
            for task in self.store.kanban_tasks_of(&owner).await.unwrap_or_default() {
                if !matches!(task.status.as_str(), "ready" | "todo" | "running") {
                    continue;
                }
                let change = neo_store::StatusChange {
                    reason: Some(why.to_owned()),
                    ..Default::default()
                };
                if self
                    .store
                    .kanban_set_status(&task.id, "blocked", change)
                    .await
                    .is_err()
                {
                    continue;
                }
                gov.audit(
                    "system",
                    "task.paused",
                    &task.id,
                    "ok",
                    serde_json::json!({"owner": owner, "why": why}),
                );
                self.notify_webhook(
                    "task.paused",
                    serde_json::json!({"name": task.title, "status": "blocked"}),
                    None,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANA: &str = "ana@ex.com";
    const BOB: &str = "bob@ex.com";

    fn held<'a>(owner: Option<&'a str>, pending: Option<&'a str>) -> Held<'a> {
        Held { owner, pending }
    }

    #[test]
    fn a_new_task_is_its_authors_and_only_an_administrator_makes_it_the_teams() {
        let new = |role, asked| owner_of_new(true, Some(ANA), role, asked);
        assert_eq!(new(Role::Operator, None).unwrap().as_deref(), Some(ANA));
        assert!(new(Role::Operator, Some(TEAM)).is_err());
        assert_eq!(new(Role::Admin, Some(TEAM)).unwrap(), None);
        assert!(new(Role::Admin, Some(BOB)).is_err());
        // `personal` mode and the command run on the server: nobody's.
        assert_eq!(
            owner_of_new(false, Some(ANA), Role::Operator, None).unwrap(),
            None
        );
        assert_eq!(
            owner_of_new(true, Some(LOCAL_LOGIN), Role::Admin, None).unwrap(),
            None
        );
    }

    #[test]
    fn rewriting_someone_elses_task_takes_it() {
        let after = |login, role, owner| owner_after_edit(true, Some(login), role, owner);
        assert_eq!(after(ANA, Role::Operator, Some(ANA)), None);
        assert_eq!(after(BOB, Role::Operator, Some(ANA)).as_deref(), Some(BOB));
        assert_eq!(after(BOB, Role::Admin, Some(ANA)).as_deref(), Some(BOB));
        assert_eq!(after(BOB, Role::Operator, None).as_deref(), Some(BOB));
        assert_eq!(after(BOB, Role::Admin, None), None);
    }

    #[test]
    fn a_handover_waits_for_the_other_person() {
        let offer = decide(ANA, Role::Operator, held(Some(ANA), None), Some(BOB), None);
        assert_eq!(offer.unwrap(), Change::Offer(BOB.into()));
        assert!(answer(ANA, Role::Operator, held(Some(ANA), Some(BOB)), true).is_err());
        assert!(answer(ANA, Role::Admin, held(Some(ANA), Some(BOB)), true).is_err());
        assert_eq!(
            answer(BOB, Role::Operator, held(Some(ANA), Some(BOB)), true).unwrap(),
            Change::Assign {
                owner: Some(BOB.into()),
                results: None
            }
        );
        assert_eq!(
            answer(BOB, Role::Operator, held(Some(ANA), Some(BOB)), false).unwrap(),
            Change::Withdraw
        );
    }

    #[test]
    fn another_operator_changes_nothing_of_the_ownership() {
        for (to, results) in [
            (Some(BOB), None),
            (Some("me"), None),
            (Some(TEAM), None),
            (None, Some(RESULTS_TEAM)),
        ] {
            assert!(
                decide(BOB, Role::Operator, held(Some(ANA), None), to, results).is_err(),
                "{to:?} {results:?}"
            );
        }
        // An administrator takes over or gives to the team, but does not open the results of another.
        assert!(decide(BOB, Role::Admin, held(Some(ANA), None), Some("me"), None).is_ok());
        assert!(decide(
            BOB,
            Role::Admin,
            held(Some(ANA), None),
            None,
            Some(RESULTS_TEAM)
        )
        .is_err());
    }

    #[test]
    fn results_are_the_owners_unless_shared() {
        assert!(may_read(
            true,
            ANA,
            Role::Operator,
            Some(ANA),
            RESULTS_OWNER
        ));
        assert!(!may_read(
            true,
            BOB,
            Role::Operator,
            Some(ANA),
            RESULTS_OWNER
        ));
        assert!(may_read(true, BOB, Role::Operator, Some(ANA), RESULTS_TEAM));
        assert!(may_read(true, BOB, Role::Admin, Some(ANA), RESULTS_OWNER));
        assert!(may_read(true, BOB, Role::Operator, None, RESULTS_TEAM));
        assert!(may_read(
            false,
            BOB,
            Role::Operator,
            Some(ANA),
            RESULTS_OWNER
        ));
    }
}
