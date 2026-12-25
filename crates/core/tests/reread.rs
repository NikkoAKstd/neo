//! A file read again a moment later, unchanged, is not sent a second time; in every case where the model may
//! need the text, it gets it in full.

use neo_core::context::{already_shown, pruned_text, ALREADY_SHOWN, REREAD_NEAR};
use neo_core::llm::ChatMessage;
use serde_json::{json, Value};

fn msg(role: &str, content: &str) -> ChatMessage {
    ChatMessage {
        role: role.into(),
        content: content.into(),
        tool_calls: None,
        tool_call_id: None,
    }
}

/// A reply that makes these calls (name, arguments), and the results known so far.
fn round(n: usize, calls: &[(&str, Value, Option<&str>)]) -> Vec<ChatMessage> {
    let id = |i: usize| format!("c{n}_{i}");
    let list: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(i, (name, args, _))| {
            json!({"id": id(i), "type": "function",
                   "function": {"name": name, "arguments": args.to_string()}})
        })
        .collect();
    let mut out = vec![ChatMessage {
        tool_calls: Some(json!(list)),
        ..msg("assistant", "")
    }];
    for (i, (_, _, result)) in calls.iter().enumerate() {
        if let Some(r) = result {
            out.push(ChatMessage {
                tool_call_id: Some(id(i)),
                ..msg("tool", r)
            });
        }
    }
    out
}

fn text() -> String {
    (1..400).map(|n| format!("{n}|let x{n} = {n};\n")).collect()
}

/// A first reading, then `between`, then the same call again: is the text already there?
fn again(first: &str, between: Vec<ChatMessage>) -> bool {
    let mut m = vec![msg("user", "look")];
    m.extend(round(
        1,
        &[("read_file", json!({"path": "a.rs"}), Some(first))],
    ));
    m.extend(between);
    m.extend(round(9, &[("read_file", json!({"path": "a.rs"}), None)]));
    already_shown(&m, "read_file", r#"{ "path": "a.rs" }"#, &text())
}

#[test]
fn the_same_reading_a_moment_later_is_already_shown() {
    assert!(again(&text(), vec![]));
    let other = round(2, &[("shell_exec", json!({"command": "ls"}), Some("a.rs"))]);
    assert!(again(&text(), other));
}

#[test]
fn a_file_that_changed_is_sent() {
    assert!(!again(&text().replace("x7 ", "y7 "), vec![]));
}

#[test]
fn after_an_edit_the_file_is_sent_even_if_it_reads_the_same() {
    for tool in ["patch_file", "write_file"] {
        let edit = round(2, &[(tool, json!({"path": "a.rs"}), Some("ok"))]);
        assert!(!again(&text(), edit), "{tool}");
    }
}

#[test]
fn a_reading_removed_from_the_conversation_does_not_count() {
    assert!(!again(&pruned_text(&text()), vec![]));
}

#[test]
fn a_model_that_insists_gets_the_text() {
    let told = round(
        2,
        &[("read_file", json!({"path": "a.rs"}), Some(ALREADY_SHOWN))],
    );
    assert!(!again(&text(), told));
}

#[test]
fn a_reading_far_above_is_sent_again() {
    let far = "word ".repeat(REREAD_NEAR as usize * 2);
    assert!(!again(&text(), vec![msg("user", &far)]));
}

#[test]
fn other_files_other_tools_and_small_results_are_left_alone() {
    let t = text();
    let mut m = round(1, &[("read_file", json!({"path": "a.rs"}), Some(&t))]);
    m.extend(round(
        2,
        &[("shell_exec", json!({"command": "x"}), Some(&t))],
    ));
    // The same text from another file, or from a command, is not the reading asked for.
    assert!(!already_shown(&m, "read_file", r#"{"path":"copy.rs"}"#, &t));
    assert!(!already_shown(&m, "shell_exec", r#"{"command":"x"}"#, &t));
    let mut m = round(1, &[("read_file", json!({"path": "b"}), Some("1|short\n"))]);
    m.extend(round(2, &[("read_file", json!({"path": "b"}), None)]));
    assert!(!already_shown(
        &m,
        "read_file",
        r#"{"path":"b"}"#,
        "1|short\n"
    ));
}

#[test]
fn two_same_calls_in_one_reply_are_answered_once() {
    let t = text();
    let call = || json!({"path": "a.rs"});
    let m = round(
        1,
        &[("read_file", call(), Some(&t)), ("read_file", call(), None)],
    );
    assert!(already_shown(&m, "read_file", r#"{"path":"a.rs"}"#, &t));
}
