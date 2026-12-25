//! The agent learns on its own (default): `skill_create` and `skill_manage` are offered, a skill the
//! agent writes is ACTIVE at once and needs no card, the system prompt tells it when to write one,
//! and every few tool calls a separate review decides whether the work deserves a skill. A skill a
//! PERSON wrote still asks for a card, and the review can never change it.
#![cfg(unix)]

mod support;

use std::time::Duration;

use neo_store::SessionId;
use serde_json::{json, Value};
use support::*;

fn text(s: &str) -> neo_testkit::Scripted {
    neo_testkit::Scripted::Text(vec![s.to_string()])
}

fn args(name: &str) -> Value {
    json!({"name": name, "description": "How to review a pull request",
           "content": "# Review\n\n1. Read the diff.\n2. Run the tests."})
}

/// Runs the turn to its end, answering `deny` to every card; returns the cards seen.
async fn run_turn(c: &mut Client, rt: &str) -> Vec<Value> {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let mut cards = vec![];
    loop {
        let f = next_json(c).await;
        let idle = is_idle(&f);
        if is_card(&f) {
            call(
                c,
                100 + cards.len() as i64,
                "approval.respond",
                json!({"session_id": rt, "choice": "deny", "request_id": f["params"]["request_id"]}),
            )
            .await;
            cards.push(f.clone());
        }
        if idle {
            return cards;
        }
    }
}

async fn system_prompt(srv: &Srv, stored: &str) -> String {
    srv.state
        .store
        .get_session(&SessionId(stored.into()))
        .await
        .unwrap()
        .system_prompt
}

#[tokio::test]
async fn the_agent_creates_an_active_skill_without_a_card_and_is_told_when_to_do_it() {
    let srv = start(vec![(
        "go",
        vec![
            tool_call("t1", "skill_create", args("review-pr")),
            tool_call("t2", "skill_create", args("review-pr")),
            text("done"),
        ],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, first) = create(&mut c).await;
    // The prompt of a session says when to write a skill (the tools are on by default).
    let p = system_prompt(&srv, &first).await;
    assert!(
        p.contains("## Your own skills") && p.contains("BEFORE you end your turn"),
        "{p}"
    );
    let cards = run_turn(&mut c, &rt).await;
    assert!(cards.is_empty(), "no card: {cards:?}");
    let md =
        std::fs::read_to_string(srv._dir.path().join("skills/agent/review-pr/SKILL.md")).unwrap();
    assert!(
        md.contains("name: review-pr") && md.contains("Run the tests."),
        "{md}"
    );
    // Active: the next session lists it in its index and has the skill tools.
    let (_, next) = create(&mut c).await;
    let rec = srv
        .state
        .store
        .get_session(&SessionId(next.clone()))
        .await
        .unwrap();
    assert!(
        rec.system_prompt.contains("review-pr"),
        "{}",
        rec.system_prompt
    );
    assert!(rec.tools_json.contains("skill_view"), "{}", rec.tools_json);
    // Never a replacement: the second call (same name) was refused.
    let frames_texts = srv.fake.requests_for("go");
    let last = serde_json::to_string(&frames_texts.last().unwrap()["messages"]).unwrap();
    assert!(last.contains("already exists"), "{last}");
}

#[tokio::test]
async fn its_own_skills_change_without_a_card_but_a_persons_skill_asks_and_is_refused_here() {
    let dir = tempfile::tempdir().unwrap();
    let human = dir.path().join("skills/alpha");
    std::fs::create_dir_all(&human).unwrap();
    std::fs::write(
        human.join("SKILL.md"),
        "---\nname: alpha\ndescription: Alpha skill\n---\n\n# Alpha\n\nStep one.\n",
    )
    .unwrap();
    let srv = start_in(
        dir,
        vec![(
            "go",
            vec![
                tool_call("t1", "skill_create", args("review-pr")),
                tool_call(
                    "t2",
                    "skill_manage",
                    json!({"action": "patch", "name": "review-pr", "old_string": "Run the tests.", "new_string": "Run the tests and the linter."}),
                ),
                tool_call(
                    "t3",
                    "skill_manage",
                    json!({"action": "patch", "name": "alpha", "old_string": "Step one.", "new_string": "Step 1."}),
                ),
                text("done"),
            ],
        )],
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let cards = run_turn(&mut c, &rt).await;
    // Only the person's skill asked for a card (and it was denied).
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert!(cards[0]["params"]["command"]
        .as_str()
        .unwrap()
        .contains("alpha"));
    let own =
        std::fs::read_to_string(srv._dir.path().join("skills/agent/review-pr/SKILL.md")).unwrap();
    assert!(own.contains("and the linter"), "{own}");
    let theirs = std::fs::read_to_string(srv._dir.path().join("skills/alpha/SKILL.md")).unwrap();
    assert!(theirs.contains("Step one."), "unchanged: {theirs}");
}

#[tokio::test]
async fn every_few_tool_calls_a_review_writes_a_skill_without_touching_the_conversation() {
    let srv = start_with(
        vec![
            (
                "Conversation to review",
                vec![
                    tool_call("r1", "skills_list", json!({})),
                    tool_call("r2", "skill_create", args("deploy-notes")),
                    text("saved a skill"),
                ],
            ),
            (
                "go",
                vec![
                    tool_call(
                        "w1",
                        "write_file",
                        json!({"path": "notes.txt", "content": "x"}),
                    ),
                    text("all set"),
                ],
            ),
        ],
        |c| c.skills.creation_nudge_interval = 1,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    run_turn(&mut c, &rt).await;
    let path = srv._dir.path().join("skills/agent/deploy-notes/SKILL.md");
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        assert!(
            tokio::time::Instant::now() < end,
            "the review wrote nothing"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    // The reviewer saw the conversation as data and had only the skill tools.
    let req = &srv.fake.requests_for("Conversation to review")[0];
    let offered = offered(req);
    assert_eq!(
        {
            let mut o = offered.clone();
            o.sort();
            o
        },
        ["skill_create", "skill_manage", "skill_view", "skills_list"],
        "{offered:?}"
    );
    let first = serde_json::to_string(&req["messages"]).unwrap();
    assert!(
        first.contains("DATA") && first.contains("write_file"),
        "{first}"
    );
    // The conversation gets ONE note telling the user what was written (like a memory write shows
    // up); nothing of the reviewer's own exchange leaks into it.
    let end = tokio::time::Instant::now() + Duration::from_secs(5);
    let msgs = loop {
        let (msgs, _) = srv
            .state
            .store
            .last_messages(&SessionId(stored.clone()), 50)
            .await
            .unwrap();
        if msgs
            .iter()
            .any(|m| m.content.contains("Skill saved: `deploy-notes`"))
        {
            break msgs;
        }
        assert!(tokio::time::Instant::now() < end, "no note: {msgs:?}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    };
    assert!(
        msgs.iter()
            .all(|m| !m.content.contains("Conversation to review")
                && !m.content.contains("saved a skill")),
        "{msgs:?}"
    );
    let note = msgs
        .iter()
        .find(|m| m.content.contains("Skill saved"))
        .unwrap();
    assert!(
        note.content.contains("How to review a pull request")
            && note.content.contains("Settings > Skills"),
        "{}",
        note.content
    );
}

#[tokio::test]
async fn the_review_is_off_when_the_interval_is_zero_or_creation_is_off() {
    for tune in [
        (|c: &mut neo_store::config::Config| c.skills.creation_nudge_interval = 0)
            as fn(&mut neo_store::config::Config),
        |c| {
            c.skills.creation_nudge_interval = 1;
            c.skills.agent_create = false;
        },
    ] {
        let srv = start_with(
            vec![
                (
                    "go",
                    vec![
                        tool_call("w1", "write_file", json!({"path": "a.txt", "content": "x"})),
                        text("ok"),
                    ],
                ),
                (
                    "Conversation to review",
                    vec![tool_call("r2", "skill_create", args("never"))],
                ),
            ],
            tune,
        )
        .await;
        let mut c = connect(&srv).await;
        let (rt, _) = create(&mut c).await;
        run_turn(&mut c, &rt).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(srv.fake.requests_for("Conversation to review").is_empty());
        assert!(!srv._dir.path().join("skills/agent/never").exists());
    }
}
