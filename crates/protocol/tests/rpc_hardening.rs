//! Parser hardening (R23c): `id: null`, result+error, non-object params.

use neo_protocol::{codes, parse_frame, parse_incoming, Incoming};
use serde_json::json;

#[test]
fn id_null_request_is_invalid_request() {
    let e = parse_incoming(r#"{"jsonrpc":"2.0","id":null,"method":"x"}"#).unwrap_err();
    assert_eq!(e.code, codes::INVALID_REQUEST);
    let e = parse_frame(r#"{"jsonrpc":"2.0","id":null,"method":"x","params":{}}"#).unwrap_err();
    assert_eq!(e.code, codes::INVALID_REQUEST);
}

#[test]
fn absent_id_is_still_a_notification() {
    match parse_incoming(r#"{"jsonrpc":"2.0","method":"x"}"#).unwrap() {
        Incoming::Request(r) => assert!(r.id.is_none()),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn frame_with_result_and_error_is_invalid_request() {
    let e =
        parse_incoming(r#"{"jsonrpc":"2.0","id":1,"result":{},"error":{"code":-1,"message":"m"}}"#)
            .unwrap_err();
    assert_eq!(e.code, codes::INVALID_REQUEST);
}

#[test]
fn non_object_params_are_accepted_by_the_parser() {
    for p in [json!([1, 2]), json!("s"), json!(3), json!(true)] {
        let line = json!({"jsonrpc":"2.0","id":1,"method":"m","params":p}).to_string();
        let r = parse_frame(&line).unwrap();
        assert_eq!(r.params, p);
    }
}

#[test]
fn overloaded_code_is_distinct_from_session_busy() {
    assert_eq!(codes::OVERLOADED, -32001);
    assert_ne!(codes::OVERLOADED, codes::SESSION_BUSY);
}

#[test]
fn session_not_found_code_is_4001() {
    assert_eq!(codes::SESSION_NOT_FOUND, 4001);
}

#[test]
fn salvage_id_recovers_a_usable_id_from_an_invalid_request() {
    use neo_protocol::{salvage_id, RpcId};
    let bad_method = r#"{"jsonrpc":"2.0","id":7,"method":42}"#;
    let e = parse_incoming(bad_method).unwrap_err();
    assert_eq!(e.code, codes::INVALID_REQUEST);
    assert_eq!(salvage_id(bad_method), Some(RpcId::Num(7)));
    assert_eq!(
        salvage_id(r#"{"jsonrpc":"2.0","id":"abc","method":{}}"#),
        Some(RpcId::Str("abc".into()))
    );
    // Nothing to echo: invalid JSON, non-object, null / absent / invalid id.
    for line in [
        "{nope",
        "[1]",
        r#"{"jsonrpc":"2.0","id":null,"method":1}"#,
        r#"{"jsonrpc":"2.0","method":1}"#,
        r#"{"jsonrpc":"2.0","id":1.5,"method":1}"#,
        r#"{"jsonrpc":"2.0","id":[1],"method":1}"#,
    ] {
        assert_eq!(salvage_id(line), None, "{line}");
    }
}
