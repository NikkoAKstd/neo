//! RUSTSEC-2026-0650: with serde_json's `raw_value` feature (enabled in the workspace by axum), nested
//! `$serde_json::private::RawValue` keys bypassed the depth limit of 128 and overflowed the stack: one
//! WebSocket frame of ~85 KB aborted the whole server. Parsed on a 2 MiB stack, like a Tokio worker.

fn payload(layers: usize) -> String {
    let mut nested = "1".to_string();
    for _ in 0..layers {
        let text = format!("{}{nested}{}", "[".repeat(120), "]".repeat(120))
            .replace('\\', "\\u005c")
            .replace('"', "\\u0022");
        nested = format!(r#"{{"$serde_json::private::RawValue":"{text}"}}"#);
    }
    format!(r#"{{"jsonrpc":"2.0","id":1,"method":"session.list","params":{nested}}}"#)
}

#[test]
fn a_raw_value_nesting_bomb_is_refused_without_overflowing_the_stack() {
    let frame = payload(120);
    let outcome = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || neo_protocol::rpc::parse_frame(&frame).is_ok())
        .unwrap()
        .join();
    // Reaching this line at all is the test (an overflow aborts the process); the frame may be refused.
    assert!(outcome.is_ok());
}
