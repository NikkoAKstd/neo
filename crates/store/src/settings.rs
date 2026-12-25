//! Per-profile settings document (table `profile_settings`).

use crate::sessions::now_ms;
use crate::sql::{params, OptionalExtension, TransactionBehavior};
use crate::{Result, Store, StoreError};
use serde_json::{Map, Value};

/// Largest stored document, in bytes.
pub const MAX_SETTINGS_BYTES: usize = 256 * 1024;
/// Deepest nesting accepted in a patch.
const MAX_DEPTH: usize = 16;

fn depth(v: &Value) -> usize {
    match v {
        Value::Object(m) => 1 + m.values().map(depth).max().unwrap_or(0),
        Value::Array(a) => 1 + a.iter().map(depth).max().unwrap_or(0),
        _ => 0,
    }
}

/// Merges `patch` into `base` key by key: objects merge, anything else replaces, `null` removes
/// the key. Arrays are replaced whole.
pub fn deep_merge(base: &mut Map<String, Value>, patch: &Map<String, Value>) {
    for (k, v) in patch {
        match v {
            Value::Null => {
                base.remove(k);
            }
            Value::Object(p) => {
                let slot = base
                    .entry(k.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Value::Object(b) = slot {
                    deep_merge(b, p);
                } else {
                    let mut fresh = Map::new();
                    deep_merge(&mut fresh, p);
                    *slot = Value::Object(fresh);
                }
            }
            other => {
                base.insert(k.clone(), other.clone());
            }
        }
    }
}

impl Store {
    /// The profile's settings document (an empty object when none was saved).
    pub async fn profile_settings(&self, profile: &str) -> Result<Map<String, Value>> {
        let profile = profile.to_string();
        self.read(move |conn| {
            let doc: Option<String> = conn
                .query_row(
                    "SELECT doc FROM profile_settings WHERE profile = ?1",
                    params![profile],
                    |r| r.get(0),
                )
                .optional()?;
            match doc {
                None => Ok(Map::new()),
                Some(d) => match serde_json::from_str(&d) {
                    Ok(Value::Object(m)) => Ok(m),
                    _ => Err(StoreError::Corrupt("profile settings".into())),
                },
            }
        })
        .await
    }

    /// Deep-merges `patch` into the profile's document and returns the result. Refused
    /// (`InvalidContent`/`TooLarge`) when the patch nests too deeply or the result is too big.
    pub async fn merge_profile_settings(
        &self,
        profile: &str,
        patch: Map<String, Value>,
    ) -> Result<Map<String, Value>> {
        if depth(&Value::Object(patch.clone())) > MAX_DEPTH {
            return Err(StoreError::InvalidContent(
                "settings nest too deeply".into(),
            ));
        }
        let profile = profile.to_string();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current: Option<String> = tx
                .query_row(
                    "SELECT doc FROM profile_settings WHERE profile = ?1",
                    params![profile],
                    |r| r.get(0),
                )
                .optional()?;
            let mut doc = match current.as_deref().map(serde_json::from_str) {
                None => Map::new(),
                Some(Ok(Value::Object(m))) => m,
                Some(_) => return Err(StoreError::Corrupt("profile settings".into())),
            };
            deep_merge(&mut doc, &patch);
            let text = serde_json::to_string(&doc)
                .map_err(|_| StoreError::InvalidContent("settings are not JSON".into()))?;
            if text.len() > MAX_SETTINGS_BYTES {
                return Err(StoreError::TooLarge {
                    size: text.len(),
                    max: MAX_SETTINGS_BYTES,
                });
            }
            tx.execute(
                "INSERT INTO profile_settings (profile, doc, updated_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(profile) DO UPDATE SET doc = ?2, updated_at = ?3",
                params![profile, text, now_ms()],
            )?;
            tx.commit()?;
            Ok(doc)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn merge_is_deep_and_null_removes() {
        let mut base = obj(json!({"a": {"x": 1, "y": 2}, "list": [1, 2], "gone": 1}));
        deep_merge(
            &mut base,
            &obj(json!({"a": {"y": 3, "z": 4}, "list": [9], "gone": null, "n": {"k": 1}})),
        );
        assert_eq!(
            Value::Object(base),
            json!({"a": {"x": 1, "y": 3, "z": 4}, "list": [9], "n": {"k": 1}})
        );
    }

    #[test]
    fn an_object_replaces_a_scalar() {
        let mut base = obj(json!({"model": "m"}));
        deep_merge(&mut base, &obj(json!({"model": {"default": "x"}})));
        assert_eq!(Value::Object(base), json!({"model": {"default": "x"}}));
    }
}
