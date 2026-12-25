//! Sortie JSON identique à `json.dumps(obj, indent=2)` de Python : indentation de 2, ordre des champs
//! de la structure, et caractères non ASCII échappés en `\uXXXX` (`ensure_ascii` par défaut).

use serde::Serialize;

/// Sérialise `value` comme Python. Les champs sortent dans l'ordre de déclaration de la structure.
pub fn to_python_json<T: Serialize>(value: &T) -> String {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".into());
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut buf = [0u16; 2];
            for unit in c.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}
