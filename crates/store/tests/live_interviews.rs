//! Tables `artifact_live` and `interviews`: one asker at a time, one answer per link, each delivered once.

use neo_store::{Interview, NewArtifact, NewSession, Store};

async fn session(s: &Store) -> String {
    let new = NewSession {
        model: "m".into(),
        system_prompt: "p".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    };
    s.create_session(new).await.unwrap().id.0
}

#[tokio::test]
async fn one_reader_asks_the_sources_and_the_last_figures_stay() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(&d.path().join("h.db")).unwrap();
    let new = NewArtifact {
        profile: "default".into(),
        owner: None,
        session_id: None,
        title: "Sales".into(),
        kind: "html".into(),
        language: String::new(),
        content: "<p>".into(),
    };
    let id = s.artifact_create(new).await.unwrap().id;
    assert!(s.artifact_live(&id).await.unwrap().is_none());
    s.artifact_live_set(&id, "[1]", 300).await.unwrap();
    let seen = s.artifact_live(&id).await.unwrap().unwrap();
    assert!(s.artifact_live_claim(&seen, 100).await.unwrap());
    assert!(!s.artifact_live_claim(&seen, 101).await.unwrap(), "taken");
    let mut l = s.artifact_live(&id).await.unwrap().unwrap();
    (l.data, l.fresh_at) = ("{\"a\":1}".into(), 100);
    s.artifact_live_keep(&l).await.unwrap();
    let kept = s.artifact_live(&id).await.unwrap().unwrap();
    assert_eq!((kept.data.as_str(), kept.fresh_at), ("{\"a\":1}", 100));

    // Other sources: what the old ones answered is theirs, even when it arrives late.
    s.artifact_live_set(&id, "[2]", 300).await.unwrap();
    s.artifact_live_keep(&kept).await.unwrap();
    let new = s.artifact_live(&id).await.unwrap().unwrap();
    assert_eq!((new.sources.as_str(), new.fresh_at), ("[2]", 0));
    assert!(s.artifact_live_stop(&id).await.unwrap());
    assert!(!s.artifact_live_stop(&id).await.unwrap());
}

#[tokio::test]
async fn a_link_takes_one_answer_which_is_delivered_once() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(&d.path().join("h.db")).unwrap();
    let session_id = session(&s).await;
    let i = Interview {
        id: "a1".into(),
        session_id: session_id.clone(),
        login: "alice@example.com".into(),
        title: "Site".into(),
        who: "Lea".into(),
        intro: String::new(),
        questions: "[]".into(),
        answers: None,
        created_at: 1,
        expires_at: 100,
        opened_at: None,
        answered_at: None,
        delivered_at: None,
    };
    s.interview_create(&i).await.unwrap();
    assert!(!s.interview_answer("a1", "[\"late\"]", 100).await.unwrap());
    assert!(s.interview_answer("a1", "[\"yes\"]", 50).await.unwrap());
    assert!(!s.interview_answer("a1", "[\"no\"]", 51).await.unwrap());
    let waiting = s.interviews_to_deliver().await.unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].answers.as_deref(), Some("[\"yes\"]"));
    assert!(s.interview_take("a1", 60).await.unwrap());
    assert!(!s.interview_take("a1", 60).await.unwrap(), "one turn only");
    s.interview_give_back("a1").await.unwrap();
    assert!(s.interview_take("a1", 61).await.unwrap());
    assert!(s.interviews_to_deliver().await.unwrap().is_empty());
    assert!(!s.interview_delete("other", "a1").await.unwrap());
    assert!(s.interview_delete(&session_id, "a1").await.unwrap());
}
