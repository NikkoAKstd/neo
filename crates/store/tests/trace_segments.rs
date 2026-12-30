//! Table `trace_segments`: a chain found from any of its ids, what is left open, and retention.

use neo_store::{NewSession, SegmentRow, SessionId, Store};

async fn store() -> (tempfile::TempDir, Store, SessionId) {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(&d.path().join("h.db")).unwrap();
    let id = session(&s).await;
    (d, s, id)
}

async fn session(s: &Store) -> SessionId {
    let new = NewSession {
        model: "m".into(),
        system_prompt: "sys".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    };
    s.create_session(new).await.unwrap().id
}

fn piece(session: &SessionId, trace: &str, span: &str, work: &str, at: i64) -> SegmentRow {
    SegmentRow {
        trace_id: trace.into(),
        span_id: span.into(),
        work_id: work.into(),
        session_id: session.0.clone(),
        kind: "workflow".into(),
        cause: "delegate".into(),
        origin: "none".into(),
        start_us: at,
        status: "running".into(),
        instance: "one".into(),
        ..Default::default()
    }
}

fn spans(rows: &[SegmentRow]) -> Vec<&str> {
    rows.iter().map(|r| r.span_id.as_str()).collect()
}

#[tokio::test]
async fn a_chain_is_read_from_any_of_its_ids_and_only_in_its_session() {
    let (_d, s, id) = store().await;
    // A turn, a workflow under it, the same workflow in another trace, and a turn of its own.
    let turn = piece(&id, "t1", "a", "t1", 10);
    assert_eq!(s.segment_begin(turn).await.unwrap(), "t1");
    let under = piece(&id, "t1", "b", "wf_1", 20);
    assert_eq!(
        s.segment_begin(under).await.unwrap(),
        "t1",
        "the flow of its trace"
    );
    let again = SegmentRow {
        flow: "t1".into(),
        instance: "two".into(),
        origin: "linked".into(),
        origin_trace: Some("t1".into()),
        origin_span: Some("b".into()),
        ..piece(&id, "t2", "c", "wf_1", 30)
    };
    s.segment_begin(again).await.unwrap();
    s.segment_begin(piece(&id, "t3", "d", "t3", 40))
        .await
        .unwrap();

    for from in ["t1", "wf_1", "t2"] {
        let rows = s.segments_of_chain(&id, from).await.unwrap();
        assert_eq!(spans(&rows), ["a", "b", "c"], "{from}");
    }
    let last = s.segment_last(Some(&id), "wf_1").await.unwrap().unwrap();
    assert_eq!(
        (last.span_id.as_str(), last.instance.as_str()),
        ("c", "two")
    );
    let first = s.segments_first(&id, 10).await.unwrap();
    assert_eq!(
        spans(&first),
        ["d", "c", "a"],
        "one a trace, the newest first"
    );

    let other = session(&s).await;
    assert!(s
        .segments_of_chain(&other, "wf_1")
        .await
        .unwrap()
        .is_empty());
    assert!(s
        .segment_last(Some(&other), "wf_1")
        .await
        .unwrap()
        .is_none());
    assert!(s.segment_last(None, "wf_1").await.unwrap().is_some());
}

#[tokio::test]
async fn what_was_cut_keeps_no_end_and_an_end_is_written_once() {
    let (_d, s, id) = store().await;
    s.segment_begin(piece(&id, "t1", "a", "t1", 10))
        .await
        .unwrap();
    s.segment_begin(piece(&id, "t2", "b", "t2", 20))
        .await
        .unwrap();
    let end = |status: &str| vec![("t1".to_owned(), "a".to_owned(), status.to_owned(), 15)];
    s.segments_end(end("ok")).await.unwrap();
    s.segments_end(end("error")).await.unwrap();
    let left = s.segments_running(Some(&id)).await.unwrap();
    assert_eq!(spans(&left), ["b"]);
    s.segments_interrupt(left).await.unwrap();
    let get = |t: &'static str| {
        let (s, id) = (s.clone(), id.clone());
        async move { s.segments_of_trace(&id, t).await.unwrap().remove(0) }
    };
    let (done, cut) = (get("t1").await, get("t2").await);
    assert_eq!((done.status.as_str(), done.end_us), ("ok", Some(15)));
    assert_eq!((cut.status.as_str(), cut.end_us), ("interrupted", None));
}

#[tokio::test]
async fn retention_spares_the_work_going_on_and_a_deleted_session_leaves_nothing() {
    let (_d, s, id) = store().await;
    for (trace, at) in [("old", 10), ("at-work", 11), ("new", 90)] {
        s.segment_begin(piece(&id, trace, "a", trace, at))
            .await
            .unwrap();
    }
    let ended = |t: &str, at| (t.to_owned(), "a".to_owned(), "ok".to_owned(), at);
    s.segments_end(vec![ended("old", 12), ended("new", 95)])
        .await
        .unwrap();
    assert_eq!(s.segments_prune(50).await.unwrap(), 1);
    let of = |t: &str| (t.to_owned(), "a".to_owned());
    let known = s
        .segments_instances(vec![of("old"), of("at-work"), of("new")])
        .await
        .unwrap();
    let one = || Some("one".to_owned());
    assert_eq!(known, [None, one(), one()]);

    s.delete_session(&id).await.unwrap();
    assert!(s.segments_running(None).await.unwrap().is_empty());
    // Written behind a deleted conversation: nothing comes back.
    s.segment_begin(piece(&id, "t9", "a", "t9", 99))
        .await
        .unwrap();
    assert!(s.segments_of_trace(&id, "t9").await.unwrap().is_empty());
}
