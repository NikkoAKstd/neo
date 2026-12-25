use serde_json::Value;

/// Asserts that `actual` and `expected` have the same JSON shape.
///
/// Rules:
/// - objects must have exactly the same set of keys; values are compared recursively;
/// - scalars are compared by type only (string, number, bool, null), never by value;
/// - arrays: if both are non-empty, `actual[0]` is shape-compared against EACH element
///   of `expected`; if either side is empty, the array contents are not compared
///   (length is never compared);
/// - keys listed in `ignore` are skipped at any depth: their value and type are not
///   compared, but the key must exist on both sides.
///
/// Panics with a message naming the JSON path (e.g. `$.choices[0].delta`) of the first
/// difference.
pub fn assert_same_shape(actual: &Value, expected: &Value, ignore: &[&str]) {
    if let Err(msg) = compare(actual, expected, ignore, "$") {
        panic!("shape mismatch at {msg}\n actual: {actual}\n expected: {expected}");
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn compare(a: &Value, e: &Value, ignore: &[&str], path: &str) -> Result<(), String> {
    match (a, e) {
        (Value::Object(ao), Value::Object(eo)) => {
            for k in eo.keys() {
                if !ao.contains_key(k) {
                    return Err(format!("{path}.{k}: key missing in actual"));
                }
            }
            for k in ao.keys() {
                if !eo.contains_key(k) {
                    return Err(format!("{path}.{k}: unexpected key in actual"));
                }
            }
            for (k, av) in ao {
                if ignore.contains(&k.as_str()) {
                    continue;
                }
                compare(av, &eo[k], ignore, &format!("{path}.{k}"))?;
            }
            Ok(())
        }
        (Value::Array(aa), Value::Array(ea)) => {
            if let Some(first) = aa.first() {
                for (i, ev) in ea.iter().enumerate() {
                    compare(first, ev, ignore, &format!("{path}[{i}]"))?;
                }
            }
            Ok(())
        }
        _ if type_name(a) == type_name(e) => Ok(()),
        _ => Err(format!(
            "{path}: type {} (actual) != {} (expected)",
            type_name(a),
            type_name(e)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn same_shape_ignores_listed_keys() {
        let a = json!({"id": "abc", "created": 1, "n": {"id": 5, "x": "y"}});
        let e = json!({"id": 7, "created": "t", "n": {"id": "z", "x": "w"}});
        assert_same_shape(&a, &e, &["id", "created"]);
    }

    #[test]
    #[should_panic(expected = "$.n.x")]
    fn different_type_fails() {
        assert_same_shape(&json!({"n": {"x": 1}}), &json!({"n": {"x": "s"}}), &[]);
    }

    #[test]
    #[should_panic(expected = "$.id: key missing")]
    fn ignored_key_must_still_exist() {
        assert_same_shape(&json!({}), &json!({"id": 1}), &["id"]);
    }

    #[test]
    #[should_panic(expected = "$.k: unexpected key")]
    fn extra_key_fails() {
        assert_same_shape(&json!({"k": 1}), &json!({}), &[]);
    }

    #[test]
    fn arrays_compare_first_actual_against_each_expected_when_both_non_empty() {
        assert_same_shape(&json!([{"a": 1}]), &json!([{"a": 2}, {"a": 3}]), &[]);
        assert_same_shape(&json!([]), &json!([{"a": 2}]), &[]);
        assert_same_shape(&json!([{"a": 1}]), &json!([]), &[]);
    }

    #[test]
    #[should_panic(expected = "$[1].a")]
    fn array_element_mismatch_names_index() {
        assert_same_shape(&json!([{"a": 1}]), &json!([{"a": 2}, {"a": "s"}]), &[]);
    }
}
