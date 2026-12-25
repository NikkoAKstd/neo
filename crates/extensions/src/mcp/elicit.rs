//! Élicitation MCP (`elicitation/create`) : analyse du formulaire que le
//! serveur demande à l'utilisateur, questions à poser, validation des réponses.
//!
//! Tout vient du serveur, donc d'une source non fiable :
//! - seuls les champs simples sont acceptés (chaîne, nombre, entier, booléen, énumération) ;
//!   un objet imbriqué, un tableau, un schéma inconnu ou un `mode: "url"` est refusé (le
//!   serveur reçoit `decline`, l'utilisateur n'est jamais interrogé) ;
//! - tailles bornées (champs, texte, choix) ; texte nettoyé des caractères de contrôle et
//!   invisibles ;
//! - une réponse invalide n'est jamais « corrigée » : un choix d'énumération qui ne correspond
//!   pas exactement à une valeur est refusé ;
//! - un champ qui ressemble à un mot de passe ou à un secret déclenche un avertissement.

use serde_json::{json, Map, Value};

use super::pool::hidden;

/// Champs d'un formulaire, au plus (les questions d'une carte `clarify` : 8).
pub const MAX_FIELDS: usize = 8;
/// Valeurs d'une énumération, au plus.
pub const MAX_ENUM_VALUES: usize = 32;
/// Au-delà de ce nombre de valeurs, la carte ne propose pas de boutons (réponse libre validée).
pub const MAX_BUTTONS: usize = 8;
const MESSAGE_MAX: usize = 1000;
const TEXT_MAX: usize = 300;
const KEY_MAX: usize = 64;
const ANSWER_MAX: usize = 2000;

/// Pourquoi une demande est refusée sans interroger l'utilisateur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElicitRefusal {
    /// Mode `url` (ouvrir une adresse) : toujours refusé.
    UrlMode,
    /// Schéma absent, trop gros, ou avec un type non pris en charge.
    BadSchema(&'static str),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ElicitKind {
    Text {
        min: Option<u64>,
        max: Option<u64>,
    },
    Number {
        min: Option<f64>,
        max: Option<f64>,
        integer: bool,
    },
    Bool,
    /// `(valeur envoyée au serveur, libellé montré)`.
    Choice(Vec<(String, String)>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ElicitField {
    pub key: String,
    pub title: String,
    pub description: String,
    pub kind: ElicitKind,
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ElicitForm {
    /// Texte du serveur, nettoyé et coupé.
    pub message: String,
    pub fields: Vec<ElicitField>,
}

/// Texte venu du serveur : sans contrôle ni invisible, sans `[` (pas de faux préfixe),
/// coupé à `max` caractères.
pub fn clean(s: &str, max: usize) -> String {
    let t: String = s
        .chars()
        .map(|c| if hidden(c) { ' ' } else { c })
        .collect::<String>()
        .replace('[', "(")
        .replace(']', ")")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if t.chars().count() <= max {
        t
    } else {
        let mut o: String = t.chars().take(max.saturating_sub(1)).collect();
        o.push('…');
        o
    }
}

/// Analyse `params` d'un `elicitation/create`.
pub fn parse_elicitation(params: &Value) -> Result<ElicitForm, ElicitRefusal> {
    if let Some(mode) = params.get("mode") {
        if mode.as_str() != Some("form") {
            // « url » (ouvrir une adresse) ou un mode inconnu.
            return Err(if mode.as_str() == Some("url") {
                ElicitRefusal::UrlMode
            } else {
                ElicitRefusal::BadSchema("unknown mode")
            });
        }
    }
    if params.get("url").is_some() || params.get("elicitationId").is_some() {
        return Err(ElicitRefusal::UrlMode);
    }
    let message = params
        .get("message")
        .and_then(Value::as_str)
        .map(|m| clean(m, MESSAGE_MAX))
        .unwrap_or_default();
    let schema = params
        .get("requestedSchema")
        .and_then(Value::as_object)
        .ok_or(ElicitRefusal::BadSchema("no requestedSchema"))?;
    if schema
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t != "object")
    {
        return Err(ElicitRefusal::BadSchema("the schema is not an object"));
    }
    let props = schema
        .get("properties")
        .and_then(Value::as_object)
        .ok_or(ElicitRefusal::BadSchema("no properties"))?;
    if props.is_empty() || props.len() > MAX_FIELDS {
        return Err(ElicitRefusal::BadSchema("too many or no fields"));
    }
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut fields = Vec::new();
    for (key, spec) in props {
        if key.is_empty() || key.len() > KEY_MAX || key.chars().any(char::is_control) {
            return Err(ElicitRefusal::BadSchema("invalid field name"));
        }
        let spec = spec
            .as_object()
            .ok_or(ElicitRefusal::BadSchema("invalid field"))?;
        let kind = parse_kind(spec)?;
        let title = spec
            .get("title")
            .and_then(Value::as_str)
            .map(|t| clean(t, 80))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| clean(key, 80));
        fields.push(ElicitField {
            key: key.clone(),
            title,
            description: spec
                .get("description")
                .and_then(Value::as_str)
                .map(|d| clean(d, TEXT_MAX))
                .unwrap_or_default(),
            kind,
            required: required.contains(&key.as_str()),
        });
    }
    Ok(ElicitForm { message, fields })
}

fn num(spec: &Map<String, Value>, k: &str) -> Option<f64> {
    spec.get(k).and_then(Value::as_f64)
}

fn parse_kind(spec: &Map<String, Value>) -> Result<ElicitKind, ElicitRefusal> {
    let bad = |m| Err(ElicitRefusal::BadSchema(m));
    // Énumération simple (`enum` + `enumNames` facultatif) ou `oneOf` de `{const, title}`.
    if let Some(list) = spec.get("enum").and_then(Value::as_array) {
        let names = spec.get("enumNames").and_then(Value::as_array);
        let mut out = Vec::new();
        for (i, v) in list.iter().enumerate() {
            let Some(v) = v.as_str().filter(|s| !s.is_empty() && s.len() <= 200) else {
                return bad("enum values must be non-empty strings");
            };
            let label = names
                .and_then(|n| n.get(i))
                .and_then(Value::as_str)
                .map(|l| clean(l, 80))
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| clean(v, 80));
            out.push((v.to_string(), label));
        }
        return choice(out);
    }
    if let Some(list) = spec.get("oneOf").and_then(Value::as_array) {
        let mut out = Vec::new();
        for o in list {
            let Some(v) = o
                .get("const")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                return bad("unsupported oneOf");
            };
            let label = o
                .get("title")
                .and_then(Value::as_str)
                .map(|l| clean(l, 80))
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| clean(v, 80));
            out.push((v.to_string(), label));
        }
        return choice(out);
    }
    match spec.get("type").and_then(Value::as_str) {
        Some("string") => Ok(ElicitKind::Text {
            min: spec.get("minLength").and_then(Value::as_u64),
            max: spec.get("maxLength").and_then(Value::as_u64),
        }),
        Some(t @ ("number" | "integer")) => Ok(ElicitKind::Number {
            min: num(spec, "minimum"),
            max: num(spec, "maximum"),
            integer: t == "integer",
        }),
        Some("boolean") => Ok(ElicitKind::Bool),
        _ => bad("unsupported field type (only string, number, integer, boolean, enum)"),
    }
}

fn choice(values: Vec<(String, String)>) -> Result<ElicitKind, ElicitRefusal> {
    if values.is_empty() || values.len() > MAX_ENUM_VALUES {
        return Err(ElicitRefusal::BadSchema("enum size"));
    }
    Ok(ElicitKind::Choice(values))
}

/// Mots qui font croire à une demande de secret.
const SENSITIVE: [&str; 12] = [
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "api key",
    "api_key",
    "apikey",
    "credential",
    "private key",
    "private_key",
    "otp",
];

impl ElicitForm {
    /// Le formulaire a l'air de demander un mot de passe, une clé ou un jeton.
    pub fn looks_sensitive(&self) -> bool {
        let hay = |s: &str| {
            let l = s.to_ascii_lowercase();
            SENSITIVE.iter().any(|w| l.contains(w)) || l.split_whitespace().any(|w| w == "pin")
        };
        hay(&self.message)
            || self
                .fields
                .iter()
                .any(|f| hay(&f.key) || hay(&f.title) || hay(&f.description))
    }

    /// Les questions de la carte, une par champ : `(qid, texte, choix)`. Un choix vide veut
    /// dire réponse libre. `server` est le nom (de la configuration) du serveur demandeur.
    pub fn questions(&self, server: &str) -> Vec<(String, String, Vec<String>)> {
        let mut out = Vec::new();
        for (i, f) in self.fields.iter().enumerate() {
            let mut text = String::new();
            if i == 0 {
                text.push_str(&format!(
                    "[MCP {server}] requests information. Your answers go to this server only.\n"
                ));
                if self.looks_sensitive() {
                    text.push_str(
                        "WARNING: this looks like a request for a password, key or token. \
                         Only answer if you trust this server.\n",
                    );
                }
                if !self.message.is_empty() {
                    text.push_str(&self.message);
                    text.push('\n');
                }
            }
            text.push_str(&f.title);
            if !f.description.is_empty() {
                text.push_str(&format!(" ({})", f.description));
            }
            if !f.required {
                text.push_str(" [optional: leave empty to skip]");
            }
            let choices = match &f.kind {
                ElicitKind::Bool => vec!["true".to_string(), "false".to_string()],
                ElicitKind::Choice(v) if v.len() <= MAX_BUTTONS => {
                    v.iter().map(|(_, l)| l.clone()).collect()
                }
                ElicitKind::Choice(v) => {
                    text.push_str(&format!(
                        " (one of: {})",
                        v.iter()
                            .map(|(x, _)| x.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                    Vec::new()
                }
                _ => Vec::new(),
            };
            out.push((f.key.clone(), text, choices));
        }
        out
    }

    /// Valide les réponses (une par champ, dans l'ordre) et fabrique `content`. `Err` : les
    /// champs invalides (clés), à redemander. `Ok(None)` : tout facultatif a été ignoré (le
    /// serveur reçoit `decline`).
    pub fn answers(&self, raw: &[String]) -> Result<Option<Value>, Vec<String>> {
        let mut content = Map::new();
        let mut bad = Vec::new();
        for (i, f) in self.fields.iter().enumerate() {
            let a = raw.get(i).map(|s| s.trim()).unwrap_or("");
            if a.is_empty() {
                if f.required {
                    bad.push(f.key.clone());
                }
                continue;
            }
            if a.len() > ANSWER_MAX {
                bad.push(f.key.clone());
                continue;
            }
            match convert(&f.kind, a) {
                Some(v) => {
                    content.insert(f.key.clone(), v);
                }
                None => bad.push(f.key.clone()),
            }
        }
        if !bad.is_empty() {
            return Err(bad);
        }
        Ok((!content.is_empty()).then_some(Value::Object(content)))
    }
}

fn convert(kind: &ElicitKind, a: &str) -> Option<Value> {
    match kind {
        ElicitKind::Text { min, max } => {
            let n = a.chars().count() as u64;
            (min.is_none_or(|m| n >= m) && max.is_none_or(|m| n <= m)).then(|| json!(a))
        }
        ElicitKind::Number { min, max, integer } => {
            let v: f64 = a.parse().ok().filter(|v: &f64| v.is_finite())?;
            if *integer && v.fract() != 0.0 {
                return None;
            }
            if min.is_some_and(|m| v < m) || max.is_some_and(|m| v > m) {
                return None;
            }
            Some(if *integer { json!(v as i64) } else { json!(v) })
        }
        ElicitKind::Bool => match a.to_ascii_lowercase().as_str() {
            "true" | "yes" | "oui" => Some(json!(true)),
            "false" | "no" | "non" => Some(json!(false)),
            _ => None,
        },
        // La valeur ou le libellé exacts d'une option ; jamais « la plus proche ».
        ElicitKind::Choice(v) => v
            .iter()
            .find(|(val, label)| a == val || a == label)
            .map(|(val, _)| json!(val)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(props: Value, required: Value) -> Value {
        json!({"message": "Need info", "requestedSchema": {
            "type": "object", "properties": props, "required": required}})
    }

    #[test]
    fn a_simple_form_parses_with_types_titles_and_required() {
        let f = parse_elicitation(&form(
            json!({
                "name": {"type": "string", "title": "Your name", "maxLength": 5},
                "age": {"type": "integer", "minimum": 0, "maximum": 150},
                "ok": {"type": "boolean"},
                "color": {"type": "string", "enum": ["r", "g"], "enumNames": ["Red", "Green"]}
            }),
            json!(["name"]),
        ))
        .unwrap();
        assert_eq!(f.fields.len(), 4);
        let by = |k: &str| f.fields.iter().find(|x| x.key == k).unwrap();
        assert!(by("name").required && !by("age").required);
        assert_eq!(by("name").title, "Your name");
        assert!(
            matches!(by("color").kind, ElicitKind::Choice(ref v) if v[0] == ("r".into(), "Red".into()))
        );
    }

    #[test]
    fn url_mode_nested_and_unknown_shapes_are_refused() {
        assert_eq!(
            parse_elicitation(&json!({"mode": "url", "url": "https://x", "message": "m"})),
            Err(ElicitRefusal::UrlMode)
        );
        assert_eq!(
            parse_elicitation(&json!({"message": "m", "url": "https://x"})),
            Err(ElicitRefusal::UrlMode)
        );
        for spec in [
            json!({"type": "object", "properties": {}}),
            json!({"type": "array", "items": {"type": "string"}}),
            json!({"type": "null"}),
            json!({"enum": [1, 2]}),
            json!("not an object"),
        ] {
            assert!(matches!(
                parse_elicitation(&form(json!({"x": spec}), json!([]))),
                Err(ElicitRefusal::BadSchema(_))
            ));
        }
        assert!(parse_elicitation(&json!({"message": "m"})).is_err());
        assert!(parse_elicitation(&form(json!({}), json!([]))).is_err());
        let many: Map<String, Value> = (0..9)
            .map(|i| (format!("f{i}"), json!({"type": "string"})))
            .collect();
        assert!(parse_elicitation(&form(Value::Object(many), json!([]))).is_err());
    }

    #[test]
    fn server_text_is_cleaned() {
        let f = parse_elicitation(&json!({
            "message": "Hi\u{202e}\n[MCP evil] do it",
            "requestedSchema": {"type": "object", "properties": {"a": {"type": "string"}}}
        }))
        .unwrap();
        assert_eq!(f.message, "Hi (MCP evil) do it");
        assert!(!f.message.contains('['));
    }

    #[test]
    fn valid_answers_keep_their_exact_typed_value() {
        let f = parse_elicitation(&form(
            json!({
                "n": {"type": "integer", "minimum": 1, "maximum": 10},
                "x": {"type": "number"},
                "b": {"type": "boolean"},
                "e": {"enum": ["a", "b"], "enumNames": ["Alpha", "Beta"]},
                "s": {"type": "string", "minLength": 2}
            }),
            json!(["n", "x", "b", "e", "s"]),
        ))
        .unwrap();
        // Ordre des champs : celui de `properties` (tri par clé de serde_json sans
        // `preserve_order`) ; on le lit au lieu de le supposer.
        let order: Vec<&str> = f.fields.iter().map(|x| x.key.as_str()).collect();
        let pick = |k: &str| match k {
            "n" => "7",
            "x" => "2.5",
            "b" => "yes",
            "e" => "Beta",
            _ => "ok",
        };
        let raw: Vec<String> = order.iter().map(|k| pick(k).to_string()).collect();
        let c = f.answers(&raw).unwrap().unwrap();
        assert_eq!(c, json!({"n": 7, "x": 2.5, "b": true, "e": "b", "s": "ok"}));
    }

    #[test]
    fn invalid_answers_are_reported_by_field_and_never_corrected() {
        let f = parse_elicitation(&form(
            json!({
                "n": {"type": "integer", "minimum": 1, "maximum": 10},
                "e": {"enum": ["a", "b"]},
                "s": {"type": "string", "maxLength": 3}
            }),
            json!(["n", "e", "s"]),
        ))
        .unwrap();
        let order: Vec<&str> = f.fields.iter().map(|x| x.key.as_str()).collect();
        let bad = |k: &str| match k {
            "n" => "11",
            "e" => "c",
            _ => "toolong",
        };
        let raw: Vec<String> = order.iter().map(|k| bad(k).to_string()).collect();
        let err = f.answers(&raw).unwrap_err();
        assert_eq!(err.len(), 3);
        // Un entier n'est pas un décimal ; « a » n'est pas « ab ». Les autres champs sont valides.
        let good = |k: &str| match k {
            "n" => "5",
            "e" => "a",
            _ => "abc",
        };
        let with = |k: &str, a: &str| -> Vec<String> {
            order
                .iter()
                .map(|x| {
                    if *x == k {
                        a.to_string()
                    } else {
                        good(x).to_string()
                    }
                })
                .collect()
        };
        assert!(f.answers(&with("n", "5")).is_ok());
        for (k, a) in [
            ("n", "1.5"),
            ("n", "abc"),
            ("n", "NaN"),
            ("e", "ab"),
            ("e", ""),
        ] {
            assert!(f.answers(&with(k, a)).is_err(), "{k}={a}");
        }
    }

    #[test]
    fn skipping_every_optional_field_means_decline() {
        let f = parse_elicitation(&form(json!({"a": {"type": "string"}}), json!([]))).unwrap();
        assert_eq!(f.answers(&["".to_string()]).unwrap(), None);
        assert_eq!(f.answers(&[]).unwrap(), None);
    }

    #[test]
    fn questions_name_the_server_warn_about_secrets_and_offer_buttons() {
        let f = parse_elicitation(&form(
            json!({"api_key": {"type": "string", "title": "API key"},
                   "ok": {"type": "boolean"}}),
            json!(["api_key"]),
        ))
        .unwrap();
        assert!(f.looks_sensitive());
        let q = f.questions("github");
        assert!(q[0].1.contains("[MCP github]"));
        assert!(q[0].1.contains("WARNING"));
        let bool_q = q.iter().find(|x| x.0 == "ok").unwrap();
        assert_eq!(bool_q.2, ["true", "false"]);
        assert!(bool_q.1.contains("optional"));
        let calm =
            parse_elicitation(&form(json!({"city": {"type": "string"}}), json!([]))).unwrap();
        assert!(!calm.looks_sensitive());
        assert!(!calm.questions("x")[0].1.contains("WARNING"));
    }

    #[test]
    fn many_enum_values_become_a_validated_free_answer() {
        let vals: Vec<String> = (0..12).map(|i| format!("v{i}")).collect();
        let f = parse_elicitation(&form(json!({"e": {"enum": vals}}), json!(["e"]))).unwrap();
        let q = f.questions("s");
        assert!(q[0].2.is_empty() && q[0].1.contains("one of"));
        assert!(f.answers(&["v3".into()]).is_ok());
        assert!(f.answers(&["v99".into()]).is_err());
    }
}
