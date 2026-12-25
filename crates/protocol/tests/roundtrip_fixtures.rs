use std::fs;

use neo_protocol::*;
use neo_testkit::assert_same_shape;
use serde_json::{json, Value};

fn read(rel: &str) -> String {
    fs::read_to_string(format!(
        "{}/../../tests/contract/{rel}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

/// (dir, frame) of every WS line of a recording.
fn frames(name: &str) -> Vec<(String, Value)> {
    read(&format!("recorded/{name}.jsonl"))
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|v| v.get("dir").is_some())
        .map(|v| (v["dir"].as_str().unwrap().to_string(), v["frame"].clone()))
        .collect()
}

/// Volatile keys: present on both sides, values/types not compared.
const VOLATILE: &[&str] = &[
    "id",
    "session_id",
    "turn_id",
    "offset",
    "t",
    "stored_session_id",
];

fn without_seq(mut params: Value) -> Value {
    params.as_object_mut().unwrap().remove("seq");
    params
}

#[test]
fn parse_frame_rejects_invalid_json_with_parse_error() {
    assert_eq!(parse_frame("{nope").unwrap_err().code, -32700);
}

#[test]
fn parse_frame_rejects_non_rpc_object() {
    for l in [
        "{}",
        "[1]",
        r#"{"id":1,"method":"x"}"#,
        r#"{"jsonrpc":"2.0","id":1}"#,
    ] {
        assert_eq!(parse_frame(l).unwrap_err().code, -32600, "{l}");
    }
    // A response is not a request for parse_frame.
    assert_eq!(
        parse_frame(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#)
            .unwrap_err()
            .code,
        -32600
    );
}

/// First recorded c2s request line of `session_create_prompt_stream` for `method`.
fn recorded_request(method: &str) -> Value {
    frames("session_create_prompt_stream")
        .into_iter()
        .find(|(d, f)| d == "c2s" && f["method"] == method)
        .unwrap_or_else(|| panic!("no recorded {method}"))
        .1
}

/// Unknown-field policy: `params`, `payload` and `error.data` are kept verbatim
/// (Value); unknown top-level keys of request/response/error objects are ignored.
#[test]
fn unknown_fields_survive_roundtrip() {
    // (a) unknown nested fields inside params of a real recorded request survive.
    let mut frame = recorded_request("session.create");
    let extra = json!({"future": {"a": [1, {"b": null}], "c": "x"}});
    frame["params"]
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let req = parse_frame(&frame.to_string()).unwrap();
    assert_eq!(req.params, frame["params"]);
    assert_eq!(req.params["future"], extra["future"]);
    let out: Value = serde_json::from_str(&server_request_frame(&ServerRequest {
        id: "srq-1".into(),
        method: req.method.clone(),
        params: req.params.clone(),
    }))
    .unwrap();
    assert_eq!(out["params"], frame["params"]);
    let ev: Value = serde_json::from_str(&event_frame(event_params(
        "x",
        Some("s"),
        req.params.clone(),
    )))
    .unwrap();
    assert_eq!(ev["params"]["payload"], frame["params"]);

    // (b) error.data with arbitrary nested content survives.
    let data = json!({"reason": "r", "nested": {"k": [1, 2, {"z": true}]}});
    let mut e = RpcError::new(codes::SESSION_BUSY, "busy");
    e.data = Some(data.clone());
    let out: Value = serde_json::from_str(&response_err(Some(RpcId::Num(9)), e.clone())).unwrap();
    assert_eq!(out["error"]["data"], data);
    let Ok(Incoming::Response {
        error: Some(back), ..
    }) = parse_incoming(&out.to_string())
    else {
        panic!("not a response")
    };
    assert_eq!(back, e);

    // (c) unknown top-level keys do not fail parsing and are not reproduced.
    let mut req_frame = recorded_request("prompt.submit");
    req_frame["unknown_top"] = json!(1);
    let req = parse_frame(&req_frame.to_string()).unwrap();
    assert_eq!(req.method, "prompt.submit");
    let resp = parse_incoming(r#"{"jsonrpc":"2.0","id":3,"result":{"ok":1},"unknown_top":true}"#);
    assert_eq!(
        resp,
        Ok(Incoming::Response {
            id: RpcId::Num(3),
            result: Some(json!({"ok": 1})),
            error: None
        })
    );
    let resp = parse_incoming(
        r#"{"jsonrpc":"2.0","id":3,"error":{"code":1,"message":"m","unknown_err":1}}"#,
    );
    assert_eq!(
        resp,
        Ok(Incoming::Response {
            id: RpcId::Num(3),
            result: None,
            error: Some(RpcError::new(1, "m"))
        })
    );
    let line = response_err(Some(RpcId::Num(3)), RpcError::new(1, "m"));
    assert!(!line.contains("unknown"));
}

#[test]
fn event_params_key_set_and_seq_is_not_emitted() {
    let g = event_params("sessions.changed", Some(""), json!({}));
    assert_eq!(g["session_id"], "");
    assert_eq!(g.as_object().unwrap().len(), 3);
    for k in ["type", "session_id", "payload"] {
        assert!(g.get(k).is_some(), "{k}");
    }
    let r: Value = serde_json::from_str(&gateway_ready_frame(json!({}))).unwrap();
    assert!(r["params"].get("session_id").is_none());
    assert!(r["params"].get("seq").is_none());
}

#[test]
fn event_frame_matches_recorded_event_shape() {
    let (mut n, mut globals) = (0, 0);
    for name in ["ws_ready", "session_create_prompt_stream"] {
        for (dir, frame) in frames(name) {
            if dir != "s2c" || frame["method"] != "event" {
                continue;
            }
            let p = &frame["params"];
            let sid = p.get("session_id").map(|s| s.as_str().unwrap());
            if p["type"] == "gateway.ready" {
                assert_eq!(sid, None, "gateway.ready has no session_id");
            } else {
                assert!(sid.is_some(), "every other event carries session_id");
            }
            if sid == Some("") {
                globals += 1;
            }
            let built = event_params(p["type"].as_str().unwrap(), sid, p["payload"].clone());
            // seq is the session layer's job: never emitted by event_params.
            assert!(built.get("seq").is_none());
            assert_same_shape(&built, &without_seq(p.clone()), VOLATILE);
            let line: Value = serde_json::from_str(&event_frame(built)).unwrap();
            assert_eq!(line["jsonrpc"], "2.0");
            assert_eq!(line["method"], "event");
            assert_eq!(line.as_object().unwrap().len(), 3);
            n += 1;
        }
    }
    assert!(n > 10, "only {n} events checked");
    assert!(
        globals >= 2,
        "global events (session_id \"\") must be recorded"
    );
}

#[test]
fn recorded_requests_parse_into_right_variant() {
    for name in ["ws_ready", "session_create_prompt_stream"] {
        for (dir, frame) in frames(name) {
            if dir != "c2s" {
                continue;
            }
            let Ok(Incoming::Request(r)) = parse_incoming(&frame.to_string()) else {
                panic!("not a request: {frame}")
            };
            assert_eq!(r.method, frame["method"].as_str().unwrap());
            assert_eq!(r.id, Some(RpcId::Num(frame["id"].as_i64().unwrap())));
            assert_eq!(r.params, frame["params"]);
        }
    }
}

#[test]
fn recorded_responses_serialize_back() {
    for (dir, frame) in frames("session_create_prompt_stream") {
        if dir == "s2c" && frame.get("result").is_some() {
            let id = RpcId::Num(frame["id"].as_i64().unwrap());
            let out: Value =
                serde_json::from_str(&response_ok(id, frame["result"].clone())).unwrap();
            assert_eq!(out, frame);
        }
    }
}

#[test]
fn parse_incoming_accepts_client_response_to_server_request() {
    let ok = parse_incoming(r#"{"jsonrpc":"2.0","id":"srq-ab12","result":{"choice":"once"}}"#);
    assert_eq!(
        ok,
        Ok(Incoming::Response {
            id: RpcId::Str("srq-ab12".into()),
            result: Some(json!({"choice": "once"})),
            error: None
        })
    );
    let err = parse_incoming(
        r#"{"jsonrpc":"2.0","id":"srq-ab12","error":{"code":-32000,"message":"no"}}"#,
    );
    let Ok(Incoming::Response {
        error: Some(e),
        result: None,
        ..
    }) = err
    else {
        panic!("{err:?}")
    };
    assert_eq!(e.code, codes::SESSION_BUSY);
    assert!(matches!(
        parse_incoming(r#"{"jsonrpc":"2.0","id":4,"method":"clarify.lock","params":{}}"#),
        Ok(Incoming::Request(_))
    ));
}

#[test]
fn server_request_frame_has_srq_id_and_jsonrpc_2_0() {
    let rec = frames("approval_and_clarify")
        .into_iter()
        .map(|(_, f)| f)
        .find(|f| {
            f["id"].as_str().is_some_and(|s| s.starts_with("srq-")) && f["method"] == "clarify"
        })
        .expect("recorded clarify request");
    let req = ServerRequest {
        id: "srq-1cb375b6e487".into(),
        method: "clarify".into(),
        params: rec["params"].clone(),
    };
    let line = server_request_frame(&req);
    assert!(!line.contains('\n'));
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["jsonrpc"], "2.0");
    assert!(v["id"].as_str().unwrap().starts_with("srq-"));
    assert_same_shape(&v, &rec, &["id", "params"]);
    assert_eq!(v["params"], rec["params"]);
}

#[test]
fn rpc_id_roundtrips_number_and_string() {
    for (raw, id) in [
        ("7", RpcId::Num(7)),
        (r#""srq-1""#, RpcId::Str("srq-1".into())),
    ] {
        let line = format!(r#"{{"jsonrpc":"2.0","id":{raw},"method":"m"}}"#);
        assert_eq!(parse_frame(&line).unwrap().id, Some(id.clone()));
        let out: Value = serde_json::from_str(&response_ok(id, json!({}))).unwrap();
        assert_eq!(out["id"].to_string(), raw);
    }
    let out: Value =
        serde_json::from_str(&response_err(None, RpcError::new(codes::PARSE_ERROR, "x"))).unwrap();
    assert_eq!(out["id"], Value::Null);
    assert_eq!(out["error"]["code"], -32700);
}

#[test]
fn gateway_ready_frame_matches_recording() {
    let (_, rec) = frames("ws_ready")
        .into_iter()
        .find(|(d, _)| d == "s2c")
        .unwrap();
    assert_eq!(rec["params"]["type"], "gateway.ready");
    let line = gateway_ready_frame(rec["params"]["payload"].clone());
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v, rec);
}
