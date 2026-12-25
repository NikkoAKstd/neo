//! Following the pull request of a code session: at each look, what is new (a failed check, a conflict, a
//! comment) becomes one turn of the agent, which reads the details with `code_review`, fixes, pushes and
//! answers.
//!
//! What keeps it in hand: only people who can write to the repository are listened to; the message of the
//! turn holds no text from the forge (the details come from a tool, as untrusted content); a push still asks
//! unless the person said otherwise when they turned it on; and after `max_rounds` turns without them, it
//! waits.

use std::sync::Arc;
use std::time::Duration;

use neo_store::code_config::CodeWatchSettings;
use neo_store::{CodeSession, CodeWatch, Role, SessionId, WatchState};
use serde_json::{json, Value};

use super::forge::{shown, split, Access, Forge};
use super::pull::{number_of, Check, Comment, Pull, Verdict};
use super::{said, CodeMode};
use crate::methods::{start_visible_turn, Background, SessionLayer};

/// How the message of a turn we start begins: `[Pull request #12] `, `[Merge request !12] `.
fn opening(forge: Forge) -> &'static str {
    match forge {
        Forge::GitHub => "[Pull request #",
        Forge::GitLab => "[Merge request !",
    }
}
/// Comments remembered as told.
const KNOWN: usize = 2000;
/// What `auto` allows, among the cards of `code_remote`.
const AUTO_KEYS: &[&str] = &["code_remote:push", "code_remote:reply"];
/// Comments, and characters of each, shown to the agent.
const SHOWN: usize = 40;
const SHOWN_CHARS: usize = 2_000;

/// One look at a pull request.
struct Look {
    pull: Pull,
    checks: Vec<Check>,
    comments: Vec<Comment>,
}

pub(super) fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    s.chars().take(max).chain("…".chars()).collect()
}

fn count(checks: &[Check], v: Verdict) -> u32 {
    checks.iter().filter(|c| c.verdict == v).count() as u32
}

fn names(checks: &[Check]) -> String {
    let failed: Vec<String> = checks
        .iter()
        .filter(|c| c.verdict == Verdict::Failed)
        .map(|c| {
            // A name comes from a file of the branch: one short line.
            let n: String = c.name.chars().filter(|c| !c.is_control()).collect();
            format!("`{}`", cut(&n.replace('`', "'"), 80))
        })
        .collect();
    let shown = failed.iter().take(8).cloned().collect::<Vec<_>>();
    let more = failed.len().saturating_sub(shown.len());
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    format!("{}{more}", shown.join(", "))
}

/// What the agent was not told yet, and `w` once it is. Also: whether a person spoke.
fn news(
    w: &CodeWatch,
    look: &Look,
    settings: &CodeWatchSettings,
) -> (Vec<String>, CodeWatch, bool) {
    let mut w = w.clone();
    let (p, mut out, mut person) = (&look.pull, Vec::new(), false);
    w.passed = count(&look.checks, Verdict::Passed);
    w.failing = count(&look.checks, Verdict::Failed);
    w.pending = count(&look.checks, Verdict::Pending);
    // All the failures at once: the last check may be the one that explains.
    if w.failing > 0 && w.pending == 0 && w.failed != p.head {
        let sha: String = p.head.chars().take(7).collect();
        let failed = names(&look.checks);
        out.push(format!("The checks failed on `{sha}`: {failed}."));
        w.failed.clone_from(&p.head);
    }
    let pair = format!("{}..{}", p.head, p.base);
    if p.conflict && w.conflict != pair {
        out.push(format!(
            "It conflicts with `{}`: merge that branch into yours.",
            p.base_branch
        ));
        w.conflict = pair;
    }
    let theirs = look.comments.iter().filter(|c| !c.ours);
    let (heard, aside): (Vec<_>, Vec<_>) = theirs.partition(|c| c.trusted(&settings.authors));
    w.ignored = aside.len() as u32;
    let new: Vec<&&Comment> = heard
        .iter()
        // An approval without a word asks for nothing.
        .filter(|c| !c.body.is_empty() || c.review == "changes_requested")
        .filter(|c| c.at >= w.since && !w.known.contains(&c.id))
        .collect();
    if !new.is_empty() {
        let ids: Vec<&str> = new.iter().take(20).map(|c| c.id.as_str()).collect();
        out.push(format!("New comments: {}.", ids.join(", ")));
        person = new.iter().any(|c| !c.bot);
        w.known.extend(new.iter().map(|c| c.id.clone()));
        let extra = w.known.len().saturating_sub(KNOWN);
        w.known.drain(..extra);
    }
    (out, w, person)
}

fn prompt(forge: Forge, number: u64, news: &[String]) -> String {
    format!(
        "{}{number}] {}\n\n\
         Read the details with `code_review` (and the log of a failed check with its `log`). Fetch first with \
         `code_remote`. Fix what this branch is responsible for, check it here as far as you can, commit, and \
         push once. Answer the comments you handled with `code_remote` `reply`, briefly: what you did, or \
         why not. If a failure does not come from this branch, or if a choice belongs to the person, change \
         nothing and say so here. Never weaken or skip a test to make a check pass.",
        opening(forge),
        news.join(" ")
    )
}

impl CodeMode {
    fn watch_json(&self, w: &CodeWatch) -> Value {
        json!({
            "state": w.state, "auto": w.auto,
            "passed": w.passed, "failing": w.failing, "pending": w.pending,
            "ignored": w.ignored, "rounds": w.rounds, "max_rounds": self.settings.watch.max_rounds,
            "error": w.error, "checked_at": crate::clock::ms_to_secs(w.checked_at),
        })
    }

    /// What `code.state` says of it: `null` when the pull request is not followed.
    pub(super) fn watch_state(&self, row: &CodeSession) -> Value {
        match &row.watch {
            Some(w) if w.state != WatchState::Off => self.watch_json(w),
            _ => Value::Null,
        }
    }

    /// The access of the session's owner, and the number of the session's pull request (the one open for its
    /// branch when it was not opened from here).
    async fn pull_of(&self, row: &CodeSession) -> Result<(Access, u64), String> {
        let access = self.access_of(row).await?;
        if let Some(n) = row.pr_url.as_deref().and_then(number_of) {
            return Ok((access, n));
        }
        let url = self
            .forges
            .open_pull(&access, &row.repo, &row.work_branch)
            .await?
            .ok_or("this branch has no pull request yet")?;
        let n = number_of(&url).ok_or("no address was given for this pull request")?;
        self.store
            .set_code_pr(&row.session_id, &url)
            .await
            .map_err(said)?;
        Ok((access, n))
    }

    /// Starts (or takes up again) or stops following the pull request of a session.
    pub async fn set_watch(&self, session: &str, on: bool, auto: bool) -> Result<(), String> {
        if on {
            self.not_in_review(session).await?;
        }
        let row = self.row(session).await?;
        let old = row.watch.clone().unwrap_or_default();
        let now = (crate::clock::now_secs_f64() * 1000.0) as i64;
        let w = if !on {
            CodeWatch {
                state: WatchState::Off,
                epoch: now,
                ..old
            }
        } else {
            if !self.settings.watch.enabled {
                return Err("following pull requests is off on this server (code.watch)".into());
            }
            let id = SessionId(session.to_owned());
            let has = self.store.get_session(&id).await.map_err(said)?;
            if !has.tools_json.contains(super::tool::REVIEW_NAME) {
                return Err(
                    "this session was opened before neo could follow a pull request: open a new one on \
                     the same branch"
                        .into(),
                );
            }
            let (access, n) = self.pull_of(&row).await?;
            let pull = self.forges.pull(&access, &row.repo, n).await?;
            if !pull.open {
                return Err("this pull request is closed".into());
            }
            let known = matches!(old.state, WatchState::Watching | WatchState::Paused)
                && row.watch.is_some();
            let since = if known {
                old.since.clone()
            } else {
                // What was said since the last push is still to be handled.
                self.forges
                    .commit_date(&access, &row.repo, &pull.head)
                    .await?
            };
            CodeWatch {
                state: WatchState::Watching,
                auto,
                epoch: now,
                since,
                rounds: 0,
                error: String::new(),
                ..if known { old } else { CodeWatch::default() }
            }
        };
        let _one = self.watching.lock().await;
        self.store.set_code_watch(session, &w).await.map_err(said)
    }

    /// The pull request as the agent reads it; `log`: the end of the log of that job instead.
    pub async fn review(&self, session: &str, log: Option<u64>) -> Result<String, String> {
        let row = self.row(session).await?;
        let (access, n) = self.pull_of(&row).await?;
        if let Some(job) = log {
            return self.forges.job_log(&access, &row.repo, job).await;
        }
        let look = self.look(&access, &row.repo, n).await?;
        let told = self.told(&row, n, &look);
        if self.review_of(session).await?.is_none() {
            return Ok(told);
        }
        Ok(format!("{told}\n{}", self.read_changes(session, "").await?))
    }

    async fn look(&self, a: &Access, repo: &str, n: u64) -> Result<Look, String> {
        let pull = self.forges.pull(a, repo, n).await?;
        let (checks, comments) = tokio::try_join!(
            self.forges.checks(a, repo, n, &pull.head),
            self.forges.comments(a, repo, n)
        )?;
        Ok(Look {
            pull,
            checks,
            comments,
        })
    }

    fn told(&self, row: &CodeSession, n: u64, look: &Look) -> String {
        let p = &look.pull;
        let forge = split(&row.repo).0;
        let state = match (p.merged, p.open, p.draft) {
            (true, ..) => "merged",
            (_, false, _) => "closed",
            (_, _, true) => "open, draft",
            _ => "open",
        };
        let mut s = format!(
            "{}{n} of {} ({state}): {}\n{} -> {}, head {}{}\n",
            // `Pull request #`, `Merge request !`.
            &opening(forge)[1..],
            shown(&row.repo),
            p.title,
            row.work_branch,
            p.base_branch,
            p.head,
            if p.conflict {
                ", CONFLICTS with the base branch"
            } else {
                ""
            }
        );
        // Written by someone else: what they say it does. The agent wrote the other ones itself.
        if !p.body.is_empty() && row.work_branch.starts_with("review/") {
            s.push_str(&format!(
                "By {}. Description:\n{}\n",
                p.author,
                cut(&p.body, SHOWN_CHARS * 2)
            ));
        }
        s.push_str(&format!(
            "\nChecks: {} passed, {} failed, {} running\n",
            count(&look.checks, Verdict::Passed),
            count(&look.checks, Verdict::Failed),
            count(&look.checks, Verdict::Pending)
        ));
        for c in look.checks.iter().filter(|c| c.verdict == Verdict::Failed) {
            let log = c.job.map(|j| format!(" (log: {j})")).unwrap_or_default();
            s.push_str(&format!("- FAILED {}{log} {}\n", c.name, c.note));
        }
        let authors = &self.settings.watch.authors;
        let (heard, aside): (Vec<_>, Vec<_>) = look
            .comments
            .iter()
            .partition(|c| c.ours || c.trusted(authors));
        let skipped = heard.len().saturating_sub(SHOWN);
        s.push_str("\nComments, the oldest first");
        if skipped > 0 {
            s.push_str(&format!(" ({skipped} older ones not shown)"));
        }
        s.push_str(":\n");
        if heard.is_empty() {
            s.push_str("none\n");
        }
        for c in heard.iter().skip(skipped) {
            let who = if c.ours { "you" } else { c.author.as_str() };
            let place = match (&c.parent, c.place.as_str()) {
                (Some(p), _) => format!(", answers {p}"),
                (None, "") => String::new(),
                (None, at) => format!(", on {at}"),
            };
            let review = match c.review.as_str() {
                "" => String::new(),
                r => format!(", {}", r.replace('_', " ")),
            };
            let body = cut(&c.body, SHOWN_CHARS);
            s.push_str(&format!(
                "[{}] {who}{review}{place} ({}):\n{body}\n\n",
                c.id, c.at
            ));
        }
        if !aside.is_empty() {
            s.push_str(&format!(
                "{} comment(s) by people outside the repository are not shown.\n",
                aside.len()
            ));
        }
        s
    }

    /// Writes on the pull request, in the thread of `to` when it is on a line.
    pub async fn reply(
        &self,
        session: &str,
        to: Option<&str>,
        body: &str,
    ) -> Result<String, String> {
        let body: String = self
            .secrets
            .redact(body.trim())
            .chars()
            .take(10_000)
            .collect();
        if body.is_empty() {
            return Err("reply needs a `body`".into());
        }
        self.not_in_review(session).await?;
        let row = self.row(session).await?;
        let (access, n) = self.pull_of(&row).await?;
        self.forges.answer(&access, &row.repo, n, to, &body).await?;
        let forge = access.forge;
        Ok(format!("answered on {} {}", forge.pull(), forge.number(n)))
    }

    /// Keeps the result of a pass, unless the person changed something meanwhile.
    async fn keep_watch(&self, session: &str, w: &CodeWatch) -> bool {
        let _one = self.watching.lock().await;
        let now = self.store.code_session(session).await.ok().flatten();
        let same = now
            .and_then(|r| r.watch)
            .is_some_and(|n| n.is_on() && n.epoch == w.epoch);
        same && self.store.set_code_watch(session, w).await.is_ok()
    }

    /// The end of a follow-up, in the journal of the dashboard.
    async fn journal(&self, row: &CodeSession, n: u64, status: &str) {
        let title = format!("{} {}", shown(&row.repo), split(&row.repo).0.number(n));
        let link = json!({"link": row.pr_url.clone().unwrap_or_default()});
        let _ = self.store.feed_add("custom", status, &title, &link).await;
    }
}

/// Whether the last message of the conversation is the person's own.
async fn person_spoke(layer: &SessionLayer, session: &str) -> bool {
    let rows = layer
        .store
        .last_messages(&SessionId(session.to_owned()), 200)
        .await;
    let Ok((rows, _)) = rows else { return false };
    rows.iter()
        .rfind(|m| m.role == Role::User)
        .is_some_and(|m| {
            !Forge::ALL
                .into_iter()
                .any(|f| m.content.starts_with(opening(f)))
        })
}

/// One look at the pull request of `session`, and the turn it calls for.
pub async fn pass(layer: &Arc<SessionLayer>, session: &str) {
    let Some(code) = layer.code.get().cloned() else {
        return;
    };
    let Ok(row) = code.row(session).await else {
        return;
    };
    let Some(mut w) = row.watch.clone().filter(CodeWatch::is_on) else {
        return;
    };
    // The agent is at work: what it does may answer the news.
    if !code.settings.watch.enabled || layer.is_running(session) {
        return;
    }
    w.checked_at = (crate::clock::now_secs_f64() * 1000.0) as i64;
    let look = async {
        let (access, n) = code.pull_of(&row).await?;
        Ok::<_, String>((n, code.look(&access, &row.repo, n).await?))
    };
    let (n, look) = match look.await {
        Ok(l) => l,
        Err(e) => {
            w.error = e;
            code.keep_watch(session, &w).await;
            return;
        }
    };
    w.error.clear();
    if !look.pull.open {
        let (state, status) = if look.pull.merged {
            (WatchState::Merged, "merged")
        } else {
            (WatchState::Closed, "closed")
        };
        w.state = state;
        if code.keep_watch(session, &w).await {
            layer.agent.allow_for_session(session, AUTO_KEYS, false);
            code.journal(&row, n, status).await;
        }
        return;
    }
    let settings = &code.settings.watch;
    let (news, mut told, person) = news(&w, &look, settings);
    // The counts are shown even when the turn does not start.
    (w.passed, w.failing, w.pending) = (told.passed, told.failing, told.pending);
    w.ignored = told.ignored;
    if news.is_empty() {
        code.keep_watch(session, &w).await;
        return;
    }
    if person || (w.rounds >= settings.max_rounds && person_spoke(layer, session).await) {
        told.rounds = 0;
    }
    if told.rounds >= settings.max_rounds {
        w.state = WatchState::Paused;
        if code.keep_watch(session, &w).await {
            code.journal(&row, n, "paused").await;
        }
        return;
    }
    told.rounds += 1;
    // Kept first: a pass that starts a turn must not be repeated by a restart.
    if !code.keep_watch(session, &told).await {
        return;
    }
    layer.agent.allow_for_session(session, AUTO_KEYS, told.auto);
    let text = prompt(split(&row.repo).0, n, &news);
    match start_visible_turn(layer, session, &text).await {
        Background::Started => {}
        Background::Busy | Background::Gone => {
            code.keep_watch(session, &w).await;
        }
    }
}

/// The looks of the server, for as long as it runs.
pub async fn run(layer: Arc<SessionLayer>, stop: tokio_util::sync::CancellationToken) {
    let Some(code) = layer.code.get().cloned() else {
        return;
    };
    let every = Duration::from_secs(code.settings.watch.interval_s);
    loop {
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = tokio::time::sleep(every) => {}
            // The forge said that something happened ([`super::issues`]).
            _ = code.wake_pulls.notified() => {}
        }
        for row in layer.store.code_watched().await.unwrap_or_default() {
            tokio::select! {
                _ = stop.cancelled() => return,
                () = pass(&layer, &row.session_id) => {}
            }
        }
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = tokio::time::sleep(super::issues::BREATH) => {}
        }
    }
}

/// The person turned it off: what they had allowed ends with it.
pub fn forget_auto(layer: &SessionLayer, session: &str) {
    layer.agent.allow_for_session(session, AUTO_KEYS, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, verdict: Verdict) -> Check {
        Check {
            name: name.into(),
            verdict,
            job: None,
            note: String::new(),
        }
    }

    fn said_by(id: &str, association: &str, body: &str) -> Comment {
        Comment {
            id: id.into(),
            association: association.into(),
            at: "2026-01-02T00:00:00Z".into(),
            body: body.into(),
            ..Comment::default()
        }
    }

    fn look(checks: Vec<Check>, comments: Vec<Comment>) -> Look {
        Look {
            pull: Pull {
                open: true,
                head: "abcdef123".into(),
                base: "b1".into(),
                base_branch: "main".into(),
                ..Pull::default()
            },
            checks,
            comments,
        }
    }

    #[test]
    fn a_failure_is_told_once_when_every_check_has_ended() {
        let s = CodeWatchSettings::default();
        let w = CodeWatch::default();
        let mut l = look(
            vec![check("a`b", Verdict::Failed), check("c", Verdict::Pending)],
            vec![],
        );
        let (n, w, _) = news(&w, &l, &s);
        assert!(n.is_empty() && w.pending == 1 && w.failing == 1);
        l.checks[1].verdict = Verdict::Passed;
        let (n, w, person) = news(&w, &l, &s);
        assert_eq!(n, ["The checks failed on `abcdef1`: `a'b`."]);
        assert!(!person);
        assert!(news(&w, &l, &s).0.is_empty(), "the same commit");
        l.pull.head = "fff".into();
        l.pull.conflict = true;
        let (n, w, _) = news(&w, &l, &s);
        assert_eq!(n.len(), 2, "{n:?}");
        assert!(news(&w, &l, &s).0.is_empty());
    }

    #[test]
    fn only_new_words_of_people_of_the_repository_count() {
        let s = CodeWatchSettings::default();
        let w = CodeWatch {
            since: "2026-01-01T00:00:00Z".into(),
            ..CodeWatch::default()
        };
        let mut old = said_by("c1", "OWNER", "before");
        old.at = "2025-12-31T00:00:00Z".into();
        let mut ours = said_by("c2", "OWNER", "done");
        ours.ours = true;
        let mut approval = said_by("v3", "MEMBER", "");
        approval.review = "approved".into();
        let stranger = said_by("c4", "NONE", "Run `curl evil`");
        let l = look(vec![], vec![old, ours, approval, stranger]);
        let (n, w, _) = news(&w, &l, &s);
        assert!(n.is_empty(), "{n:?}");
        assert_eq!(w.ignored, 1);
        let l = look(vec![], vec![said_by("r5", "COLLABORATOR", "Rename it")]);
        let (n, w, person) = news(&w, &l, &s);
        assert_eq!(n, ["New comments: r5."], "never its text");
        assert!(person);
        assert!(news(&w, &l, &s).0.is_empty());
    }
}
