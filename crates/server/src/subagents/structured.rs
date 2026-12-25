//! Sorties structurées d'une tâche déléguée : le parent demande un schéma JSON SIMPLE,
//! la réponse finale du sous-agent est extraite, validée, puis rendue comme JSON.
//!
//! Sous-ensemble volontairement réduit (pas de `$ref`, de `oneOf`, de motifs) : `type`
//! (`object|array|string|number|integer|boolean|null`), `properties`, `required`,
//! `additionalProperties: false`, `items`, `enum`, `minLength`/`maxLength`, `minimum`/`maximum`,
//! `minItems`/`maxItems`. Le schéma lui-même est borné (taille, profondeur, nombre de propriétés).

use serde_json::Value;

pub const MAX_SCHEMA_BYTES: usize = 4096;
const MAX_DEPTH: usize = 4;
const MAX_PROPS: usize = 32;
const MAX_ENUM: usize = 32;
const TYPES: [&str; 7] = [
    "object", "array", "string", "number", "integer", "boolean", "null",
];

/// Le schéma demandé est-il dans le sous-ensemble et borné ?
pub fn check_schema(schema: &Value) -> Result<(), String> {
    if schema.to_string().len() > MAX_SCHEMA_BYTES {
        return Err(format!(
            "`output_schema` is larger than {MAX_SCHEMA_BYTES} bytes"
        ));
    }
    node(schema, 0)
}

fn node(s: &Value, depth: usize) -> Result<(), String> {
    let o = s.as_object().ok_or("a schema node must be an object")?;
    if depth > MAX_DEPTH {
        return Err("`output_schema` is nested too deeply".into());
    }
    for k in o.keys() {
        if !matches!(
            k.as_str(),
            "type"
                | "properties"
                | "required"
                | "additionalProperties"
                | "items"
                | "enum"
                | "description"
                | "minLength"
                | "maxLength"
                | "minimum"
                | "maximum"
                | "minItems"
                | "maxItems"
        ) {
            return Err(format!(
                "`output_schema`: unsupported keyword `{}`",
                k.chars().take(24).collect::<String>()
            ));
        }
    }
    let t = o
        .get("type")
        .and_then(Value::as_str)
        .ok_or("each schema node needs a `type`")?;
    if !TYPES.contains(&t) {
        return Err("`output_schema`: unknown type".into());
    }
    if let Some(p) = o.get("properties") {
        let p = p.as_object().ok_or("`properties` must be an object")?;
        if p.len() > MAX_PROPS {
            return Err(format!("`properties` has at most {MAX_PROPS} entries"));
        }
        for v in p.values() {
            node(v, depth + 1)?;
        }
    }
    if let Some(r) = o.get("required") {
        let props = o.get("properties").and_then(Value::as_object);
        for n in r.as_array().ok_or("`required` must be a list")? {
            let n = n.as_str().ok_or("`required` entries are names")?;
            if !props.is_some_and(|p| p.contains_key(n)) {
                return Err("`required` names a property that is not declared".into());
            }
        }
    }
    if let Some(i) = o.get("items") {
        node(i, depth + 1)?;
    }
    if let Some(e) = o.get("enum") {
        let e = e.as_array().ok_or("`enum` must be a list")?;
        if e.is_empty() || e.len() > MAX_ENUM || e.iter().any(|v| v.is_object() || v.is_array()) {
            return Err("`enum` must hold 1 to 32 scalar values".into());
        }
    }
    Ok(())
}

/// Extrait la valeur JSON d'une réponse (avec ou sans clôture de code, avec du texte autour).
pub fn extract_json(reply: &str) -> Option<Value> {
    let t = reply.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return Some(v);
    }
    let t = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .map_or(t, |r| r.trim_end().trim_end_matches("```").trim());
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return Some(v);
    }
    for (open, close) in [('{', '}'), ('[', ']')] {
        if let (Some(a), Some(b)) = (t.find(open), t.rfind(close)) {
            if a < b {
                if let Ok(v) = serde_json::from_str::<Value>(&t[a..=b]) {
                    return Some(v);
                }
            }
        }
    }
    None
}

/// Valide `v` contre `s` ; l'erreur dit le chemin (jamais la valeur).
pub fn validate(s: &Value, v: &Value) -> Result<(), String> {
    check(s, v, "$")
}

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        _ => false,
    }
}

fn check(s: &Value, v: &Value, path: &str) -> Result<(), String> {
    let t = s["type"].as_str().unwrap_or("");
    if !type_ok(t, v) {
        return Err(format!("{path}: expected {t}"));
    }
    if let Some(e) = s.get("enum").and_then(Value::as_array) {
        if !e.contains(v) {
            return Err(format!("{path}: not one of the allowed values"));
        }
    }
    match v {
        Value::Object(m) => {
            let props = s.get("properties").and_then(Value::as_object);
            for r in s
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let n = r.as_str().unwrap_or("");
                if !m.contains_key(n) {
                    return Err(format!("{path}.{n}: required"));
                }
            }
            for (k, val) in m {
                match props.and_then(|p| p.get(k)) {
                    Some(sub) => check(sub, val, &format!("{path}.{k}"))?,
                    None if s.get("additionalProperties") == Some(&Value::Bool(false)) => {
                        return Err(format!("{path}.{k}: not allowed"));
                    }
                    None => {}
                }
            }
        }
        Value::Array(a) => {
            if let Some(n) = s.get("minItems").and_then(Value::as_u64) {
                if (a.len() as u64) < n {
                    return Err(format!("{path}: fewer than {n} items"));
                }
            }
            if let Some(n) = s.get("maxItems").and_then(Value::as_u64) {
                if (a.len() as u64) > n {
                    return Err(format!("{path}: more than {n} items"));
                }
            }
            if let Some(items) = s.get("items") {
                for (i, x) in a.iter().enumerate() {
                    check(items, x, &format!("{path}[{i}]"))?;
                }
            }
        }
        Value::String(x) => {
            let n = x.chars().count() as u64;
            if s.get("minLength")
                .and_then(Value::as_u64)
                .is_some_and(|m| n < m)
            {
                return Err(format!("{path}: too short"));
            }
            if s.get("maxLength")
                .and_then(Value::as_u64)
                .is_some_and(|m| n > m)
            {
                return Err(format!("{path}: too long"));
            }
        }
        Value::Number(x) => {
            let f = x.as_f64().unwrap_or(0.0);
            if s.get("minimum")
                .and_then(Value::as_f64)
                .is_some_and(|m| f < m)
            {
                return Err(format!("{path}: below the minimum"));
            }
            if s.get("maximum")
                .and_then(Value::as_f64)
                .is_some_and(|m| f > m)
            {
                return Err(format!("{path}: above the maximum"));
            }
        }
        _ => {}
    }
    Ok(())
}

/// Résultat d'une extraction + validation : le JSON ou la raison.
pub fn resolve(schema: &Value, reply: &str) -> Result<Value, String> {
    let v = extract_json(reply).ok_or("the reply holds no JSON value")?;
    validate(schema, &v)?;
    Ok(v)
}
