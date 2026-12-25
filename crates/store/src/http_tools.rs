//! Outils HTTP « sans code » d'un profil : `http_tools:` de sa `config.yaml`. Une personne (la
//! WebUI, route réservée aux administrateurs) déclare un appel HTTP nommé que l'agent du profil peut
//! faire par l'outil `http_call` ; l'agent ne choisit que le nom et les valeurs des paramètres.
//!
//! Ce que la déclaration FIGE (jamais le modèle) :
//! - l'hôte : littéral, `https` seulement, sans identifiants dans l'URL ; les paramètres `{{nom}}`
//!   ne peuvent figurer que dans le chemin et la requête, encodés en pourcentage ;
//! - la méthode (`GET`, `POST`, `DELETE`), les en-têtes (statiques ; les secrets y sont des
//!   références `${NOM}` lues du `.env` à chaque appel, jamais le secret lui-même) ;
//! - le corps : un modèle JSON, où `{{nom}}` ne peut figurer que dans une chaîne (valeur échappée).
//!
//! Chaque appel demande une carte (« autoriser pour la session » existe) : l'agent ne fait jamais
//! une requête que la personne n'a pas vue.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Outils HTTP d'un profil, au plus.
pub const MAX_HTTP_TOOLS: usize = 16;
const MAX_PARAMS: usize = 8;
const MAX_HEADERS: usize = 8;
const MAX_DESCRIPTION: usize = 200;
const MAX_URL: usize = 1000;
const MAX_BODY: usize = 4000;
const MAX_HEADER_VALUE: usize = 400;
/// En-têtes que seul le client HTTP pose.
const FORBIDDEN_HEADERS: [&str; 8] = [
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "upgrade",
    "te",
    "trailer",
    "proxy-authorization",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HttpParam {
    /// `[a-z][a-z0-9_]{0,29}`.
    pub name: String,
    pub description: String,
    pub required: bool,
}

impl Default for HttpParam {
    fn default() -> Self {
        HttpParam {
            name: String::new(),
            description: String::new(),
            required: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HttpToolEntry {
    pub description: String,
    /// `GET`, `POST` ou `DELETE`.
    pub method: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub params: Vec<HttpParam>,
    /// Modèle JSON du corps (`POST`), ou absent.
    pub body: Option<String>,
    /// Délai d'un appel, secondes (1..=60).
    pub timeout_s: u64,
}

impl Default for HttpToolEntry {
    fn default() -> Self {
        HttpToolEntry {
            description: String::new(),
            method: "GET".into(),
            url: String::new(),
            headers: BTreeMap::new(),
            params: Vec::new(),
            body: None,
            timeout_s: 20,
        }
    }
}

fn name_ok(n: &str, max: usize) -> bool {
    let b = n.as_bytes();
    !b.is_empty()
        && b.len() <= max
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// Les `{{nom}}` d'un texte, dans l'ordre ; `Err` pour une accolade double mal fermée.
pub fn placeholders(text: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("{{") {
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else {
            return Err("an unclosed {{".into());
        };
        out.push(after[..j].trim().to_owned());
        rest = &after[j + 2..];
    }
    Ok(out)
}

/// Les noms `${NOM}` d'un en-tête ; `Err` pour une référence mal formée.
fn secret_refs(value: &str) -> Result<Vec<&str>, String> {
    let mut out = Vec::new();
    let mut rest = value;
    while let Some(i) = rest.find("${") {
        let after = &rest[i + 2..];
        let Some(j) = after.find('}') else {
            return Err("an unclosed ${".into());
        };
        let n = &after[..j];
        if n.is_empty()
            || !n.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
            || !n
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err("a secret reference is ${NAME} with NAME in A-Z, 0-9 and _".into());
        }
        out.push(n);
        rest = &after[j + 1..];
    }
    Ok(out)
}

/// Valide un outil ; l'erreur est le message affichable (jamais un secret).
pub fn validate(name: &str, e: &HttpToolEntry) -> Result<(), String> {
    macro_rules! bad {
        ($m:expr) => {
            Err(format!("http_tools.{name}: {}", $m))
        };
    }
    if !name_ok(name, 40) {
        return bad!("the name is 1-40 characters of a-z, 0-9 and _, starting with a letter");
    }
    let desc = e.description.trim();
    if desc.is_empty() || e.description.chars().count() > MAX_DESCRIPTION {
        return bad!("the description (what it does, when to use it) is 1-200 characters");
    }
    if !matches!(e.method.as_str(), "GET" | "POST" | "DELETE") {
        return bad!("the method is GET, POST or DELETE");
    }
    if e.timeout_s == 0 || e.timeout_s > 60 {
        return bad!("timeout_s is between 1 and 60");
    }
    if e.params.len() > MAX_PARAMS {
        return bad!("at most 8 parameters");
    }
    for (i, p) in e.params.iter().enumerate() {
        if !name_ok(&p.name, 30) {
            return bad!(
                "a parameter name is 1-30 characters of a-z, 0-9 and _, starting with a letter"
            );
        }
        if e.params[..i].iter().any(|q| q.name == p.name) {
            return bad!("two parameters have the same name");
        }
        if p.description.chars().count() > MAX_DESCRIPTION {
            return bad!("a parameter description is 200 characters at most");
        }
    }
    let declared = |n: &str| e.params.iter().any(|p| p.name == n);

    // URL : https, hôte littéral, paramètres seulement après l'hôte.
    if e.url.len() > MAX_URL || e.url.chars().any(char::is_control) {
        return bad!("the url is too long or holds control characters");
    }
    let Some(after_scheme) = e.url.strip_prefix("https://") else {
        return bad!("the url starts with https://");
    };
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    if authority.is_empty() || authority.contains(['{', '}', '@', ' ']) {
        return bad!("the host is written out (no parameter, no user:password@)");
    }
    if e.url.contains('#') {
        return bad!("the url has no #fragment");
    }
    // Les accolades hors `{{…}}` n'ont rien à faire dans une URL.
    let names = placeholders(&e.url).map_err(|m| format!("http_tools.{name}: {m}"))?;
    for n in &names {
        if !declared(n) {
            return bad!(format!(
                "the url uses {{{{{n}}}}}, which is not a declared parameter"
            ));
        }
    }
    let mut probe = e.url.clone();
    for n in &names {
        probe = probe.replace(&format!("{{{{{n}}}}}"), "x");
    }
    let parsed =
        url::Url::parse(&probe).map_err(|_| format!("http_tools.{name}: the url is not valid"))?;
    if parsed.host_str().is_none() || !parsed.username().is_empty() || parsed.password().is_some() {
        return bad!("the url needs a host and no user:password@");
    }

    // En-têtes : statiques, secrets par référence.
    if e.headers.len() > MAX_HEADERS {
        return bad!("at most 8 headers");
    }
    for (k, v) in &e.headers {
        if k.is_empty()
            || k.len() > 40
            || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || FORBIDDEN_HEADERS.contains(&k.to_ascii_lowercase().as_str())
        {
            return bad!(
                "a header name is letters, digits and -, and not one the client sets itself"
            );
        }
        if v.len() > MAX_HEADER_VALUE || v.chars().any(char::is_control) {
            return bad!("a header value is 400 characters at most, on one line");
        }
        if v.contains("{{") {
            return bad!("a header is fixed text and ${SECRET} references: no {{parameter}} there");
        }
        secret_refs(v).map_err(|m| format!("http_tools.{name}: header {k}: {m}"))?;
    }

    // Corps.
    match (&e.body, e.method.as_str()) {
        (Some(_), "GET" | "DELETE") => return bad!("only POST has a body"),
        (Some(b), _) => {
            if b.len() > MAX_BODY {
                return bad!("the body template is 4000 characters at most");
            }
            let used = placeholders(b).map_err(|m| format!("http_tools.{name}: {m}"))?;
            let mut probe = b.clone();
            for n in &used {
                if !declared(n) {
                    return bad!(format!(
                        "the body uses {{{{{n}}}}}, which is not a declared parameter"
                    ));
                }
                probe = probe.replace(&format!("{{{{{n}}}}}"), "x");
            }
            // Un paramètre n'est permis que DANS une chaîne : le modèle remplit alors le gabarit
            // sans pouvoir ajouter une clé ni changer un type.
            if serde_json::from_str::<serde_json::Value>(&probe).is_err() {
                return bad!(
                    "the body is a JSON document, with {{parameters}} only inside a string"
                );
            }
        }
        (None, _) => {}
    }
    Ok(())
}

/// Valide l'ensemble des outils d'un profil.
pub fn validate_all(map: &BTreeMap<String, HttpToolEntry>) -> Result<(), String> {
    if map.len() > MAX_HTTP_TOOLS {
        return Err(format!("at most {MAX_HTTP_TOOLS} http_tools"));
    }
    map.iter().try_for_each(|(n, e)| validate(n, e))
}

/// Le texte `{{nom}}` -> valeur, `esc` décidant de l'échappement (URL ou chaîne JSON).
pub fn fill(
    template: &str,
    values: &BTreeMap<String, String>,
    esc: impl Fn(&str) -> String,
) -> String {
    let mut out = template.to_owned();
    for (k, v) in values {
        out = out.replace(&format!("{{{{{k}}}}}"), &esc(v));
    }
    out
}

/// Encodage en pourcentage (tout sauf les caractères non réservés).
pub fn url_escape(v: &str) -> String {
    let mut out = String::new();
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Échappement du contenu d'une chaîne JSON (sans les guillemets).
pub fn json_escape(v: &str) -> String {
    let s = serde_json::Value::String(v.to_owned()).to_string();
    s[1..s.len() - 1].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok() -> HttpToolEntry {
        HttpToolEntry {
            description: "Météo d'une ville".into(),
            url: "https://api.example.com/v1/weather?city={{city}}".into(),
            params: vec![HttpParam {
                name: "city".into(),
                description: "La ville".into(),
                required: true,
            }],
            headers: BTreeMap::from([("Authorization".into(), "Bearer ${WEATHER_KEY}".into())]),
            ..Default::default()
        }
    }

    #[test]
    fn a_good_tool_passes_and_the_rules_hold() {
        assert_eq!(validate("weather", &ok()), Ok(()));
        let no = |f: &dyn Fn(&mut HttpToolEntry)| {
            let mut e = ok();
            f(&mut e);
            assert!(validate("weather", &e).is_err());
        };
        no(&|e| e.url = "http://api.example.com/".into());
        no(&|e| e.url = "https://{{city}}.example.com/".into());
        no(&|e| e.url = "https://user:pw@api.example.com/".into());
        no(&|e| e.url = "https://api.example.com/?q={{other}}".into());
        no(&|e| e.method = "PUT".into());
        no(&|e| e.headers = BTreeMap::from([("Host".into(), "evil".into())]));
        no(&|e| e.headers = BTreeMap::from([("X".into(), "{{city}}".into())]));
        no(&|e| e.headers = BTreeMap::from([("X".into(), "${lower}".into())]));
        no(&|e| e.body = Some("{}".into()));
        no(&|e| e.timeout_s = 0);
        no(&|e| e.description = " ".into());
        assert!(validate("Bad-Name", &ok()).is_err());
    }

    #[test]
    fn a_body_takes_parameters_only_inside_strings() {
        let mut e = ok();
        e.method = "POST".into();
        e.url = "https://api.example.com/search".into();
        e.body = Some(r#"{"q": "{{city}}", "n": 3}"#.into());
        assert_eq!(validate("s", &e), Ok(()));
        e.body = Some(r#"{"q": {{city}}}"#.into());
        assert!(validate("s", &e).is_err());
    }

    #[test]
    fn values_are_escaped_for_their_place() {
        let v = BTreeMap::from([("c".to_owned(), "a b&c=\"é\"\n".to_owned())]);
        assert_eq!(
            fill("/x?q={{c}}", &v, url_escape),
            "/x?q=a%20b%26c%3D%22%C3%A9%22%0A"
        );
        assert_eq!(
            fill(r#"{"q":"{{c}}"}"#, &v, json_escape),
            r#"{"q":"a b&c=\"é\"\n"}"#
        );
        assert!(serde_json::from_str::<serde_json::Value>(&fill(
            r#"{"q":"{{c}}"}"#,
            &v,
            json_escape
        ))
        .is_ok());
    }
}
