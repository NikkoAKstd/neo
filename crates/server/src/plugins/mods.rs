//! Mods d'interface (déclaratifs, AUCUN code tiers) : un plugin dont le manifeste porte une section
//! `mod:` apporte un **thème**, une **ligne d'état** et des **toasts**, trois fichiers JSON du dossier du plugin.
//! Voir `docs/web/extending.md`.
//!
//! Ici, tout est validé contre une liste blanche AVANT d'atteindre le navigateur ; ce que la WebUI reçoit ne
//! contient que des jetons connus, des valeurs de couleur sans fonction imbriquée (`url()`, `var()` refusés),
//! des gabarits de texte à champs fixes et des messages en texte brut. Un fichier invalide est écarté avec une
//! raison (`problems`) sans empêcher les autres parties du mod.

use std::path::Path;

use serde_json::{json, Map, Value};

use super::manifest::{HookDecl, ModFiles, PanelDecl};

const FILE_MAX_BYTES: usize = 16 * 1024;
const MAX_TEMPLATE: usize = 120;
const MAX_MESSAGE: usize = 100;
const MAX_RULES: usize = 8;
/// Taille maximale d'une page de panneau.
pub const PANEL_MAX_BYTES: usize = 256 * 1024;

/// Jetons de couleur qu'un thème peut régler : nom du jeton -> variable CSS. Ni `danger`, ni `ok`, ni `warn` :
/// le sens des couleurs d'alerte et d'approbation ne se redéfinit pas.
pub const THEME_TOKENS: [&str; 13] = [
    "bg",
    "panel",
    "panel-2",
    "raised",
    "field",
    "line",
    "line-strong",
    "text",
    "muted",
    "faint",
    "accent",
    "accent-ink",
    "accent-text",
];

/// Champs d'un gabarit de ligne d'état.
pub const STATUS_FIELDS: [&str; 8] = [
    "model",
    "profile",
    "project",
    "context_pct",
    "tokens_in",
    "tokens_out",
    "calls",
    "state",
];

const TOAST_EVENTS: [&str; 3] = ["turn_end", "connection_lost", "connection_restored"];

/// Couleur CSS : `#rgb[a]`, `#rrggbb[aa]` ou `oklch|oklab|rgb|rgba|hsl|hsla(...)` sans parenthèse imbriquée.
pub fn valid_color(s: &str) -> bool {
    if s.len() > 64 {
        return false;
    }
    if let Some(h) = s.strip_prefix('#') {
        return matches!(h.len(), 3 | 4 | 6 | 8) && h.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let Some((func, rest)) = s.split_once('(') else {
        return false;
    };
    let Some(body) = rest.strip_suffix(')') else {
        return false;
    };
    ["oklch", "oklab", "rgb", "rgba", "hsl", "hsla"].contains(&func)
        && !body.is_empty()
        && body.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'%' | b'/' | b' ' | b',' | b'-' | b'+')
        })
}

fn plain_text(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}

fn read_json(dir: &Path, file: &str) -> Result<Value, String> {
    let p = dir.join(file);
    let md = std::fs::symlink_metadata(&p).map_err(|_| format!("{file}: missing"))?;
    if !md.is_file() {
        return Err(format!("{file}: not a regular file"));
    }
    if md.len() as usize > FILE_MAX_BYTES {
        return Err(format!("{file}: larger than {FILE_MAX_BYTES} bytes"));
    }
    let text = std::fs::read_to_string(&p).map_err(|_| format!("{file}: unreadable"))?;
    serde_json::from_str(&text).map_err(|_| format!("{file}: not valid JSON"))
}

/// `{"dark": {jeton: couleur}, "light": {…}}` ; l'une ou l'autre variante peut manquer.
pub fn check_theme(v: &Value) -> Result<Value, String> {
    let o = v.as_object().ok_or("theme must be an object")?;
    let mut out = Map::new();
    for (variant, tokens) in o {
        if variant != "dark" && variant != "light" {
            return Err(format!(
                "theme: unknown variant `{}` (dark or light)",
                clip(variant)
            ));
        }
        let t = tokens
            .as_object()
            .ok_or("theme variant must be an object")?;
        let mut clean = Map::new();
        for (k, val) in t {
            if !THEME_TOKENS.contains(&k.as_str()) {
                return Err(format!("theme: unknown token `{}`", clip(k)));
            }
            match val.as_str() {
                Some(c) if valid_color(c) => {
                    clean.insert(k.clone(), json!(c));
                }
                _ => return Err(format!("theme: `{}` is not a plain color", clip(k))),
            }
        }
        out.insert(variant.clone(), Value::Object(clean));
    }
    if out
        .values()
        .all(|m| m.as_object().is_some_and(Map::is_empty))
    {
        return Err("theme: no token".into());
    }
    Ok(Value::Object(out))
}

/// `{"template": "{model} · {context_pct}%"}`.
pub fn check_status(v: &Value) -> Result<Value, String> {
    let t = v
        .get("template")
        .and_then(Value::as_str)
        .ok_or("status: `template` is required")?;
    if !plain_text(t, MAX_TEMPLATE) {
        return Err(format!(
            "status: template must be 1 to {MAX_TEMPLATE} plain characters"
        ));
    }
    let mut rest = t;
    while let Some(i) = rest.find(['{', '}']) {
        let c = rest.as_bytes()[i];
        let after = &rest[i + 1..];
        if c == b'}' {
            return Err("status: unmatched `}`".into());
        }
        let Some(j) = after.find('}') else {
            return Err("status: unclosed `{`".into());
        };
        let name = &after[..j];
        if !STATUS_FIELDS.contains(&name) {
            return Err(format!("status: unknown field `{}`", clip(name)));
        }
        rest = &after[j + 1..];
    }
    Ok(json!({ "template": t }))
}

/// `{"rules": [{"on": "turn_end", "min_seconds": 60, "message": "Terminé"}]}`.
pub fn check_toasts(v: &Value) -> Result<Value, String> {
    let rules = v
        .get("rules")
        .and_then(Value::as_array)
        .ok_or("toasts: `rules` is required")?;
    if rules.is_empty() || rules.len() > MAX_RULES {
        return Err(format!("toasts: 1 to {MAX_RULES} rules"));
    }
    let mut out = Vec::new();
    for r in rules {
        let on = r.get("on").and_then(Value::as_str).unwrap_or("");
        if !TOAST_EVENTS.contains(&on) {
            return Err(format!("toasts: unknown event `{}`", clip(on)));
        }
        let msg = r.get("message").and_then(Value::as_str).unwrap_or("");
        if !plain_text(msg, MAX_MESSAGE) {
            return Err(format!(
                "toasts: message must be 1 to {MAX_MESSAGE} plain characters"
            ));
        }
        let min = match r.get("min_seconds") {
            None | Some(Value::Null) => 0,
            Some(n) => match n.as_u64().filter(|n| *n <= 86_400 && on == "turn_end") {
                Some(n) => n,
                None => {
                    return Err("toasts: `min_seconds` is 0..=86400 and only for turn_end".into())
                }
            },
        };
        out.push(json!({"on": on, "min_seconds": min, "message": msg}));
    }
    Ok(Value::Array(out))
}

fn clip(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(24).collect()
}

/// Ce que la WebUI reçoit d'un mod actif.
pub fn view(name: &str, dir: &Path, f: &ModFiles) -> Value {
    let mut problems: Vec<String> = Vec::new();
    let mut part = |file: &Option<String>, check: fn(&Value) -> Result<Value, String>| -> Value {
        let Some(file) = file else {
            return Value::Null;
        };
        match read_json(dir, file).and_then(|v| check(&v)) {
            Ok(v) => v,
            Err(e) => {
                problems.push(e);
                Value::Null
            }
        }
    };
    let theme = part(&f.theme, check_theme);
    let status = part(&f.status, check_status);
    let toasts = part(&f.toasts, check_toasts);
    let panels: Vec<Value> = f
        .panels
        .iter()
        .map(|p| json!({"id": p.id, "title": p.title, "data": p.data}))
        .collect();
    let hooks: Vec<Value> = f.hooks.iter().map(hook_json).collect();
    json!({
        "name": name, "theme": theme, "status": status, "toasts": toasts,
        "panels": panels, "hooks": hooks, "problems": problems,
    })
}

pub fn hook_json(h: &HookDecl) -> Value {
    json!({
        "event": h.event, "command": h.command, "tools": h.tools,
        "matcher": h.matcher, "timeout_s": h.timeout_s,
    })
}

/// Pourquoi une page de panneau est refusée, `None` si elle convient. La CSP de l'iframe est la vraie garde
/// (`connect-src 'none'`, `default-src 'none'`) ; ceci écarte d'emblée ce qui chercherait à en sortir.
pub fn panel_html_problem(html: &str) -> Option<String> {
    let l = html.to_ascii_lowercase();
    for (needle, why) in [
        ("http://", "an external address"),
        ("https://", "an external address"),
        ("//cdn", "an external address"),
        ("<script src", "an external script"),
        ("<script\nsrc", "an external script"),
        ("<link", "a <link> element"),
        ("<iframe", "an <iframe>"),
        ("<object", "an <object>"),
        ("<embed", "an <embed>"),
        ("<base", "a <base> element"),
        ("@import", "an @import"),
        ("<form", "a <form>"),
        ("http-equiv", "a <meta http-equiv>"),
    ] {
        if l.contains(needle) {
            return Some(format!(
                "the panel page contains {why} (a panel must be one self-contained page)"
            ));
        }
    }
    None
}

/// La page d'un panneau : un fichier ordinaire du dossier du plugin, UTF-8, borné, sans lien symbolique
/// (ni dans le chemin), et qui passe [`panel_html_problem`].
pub fn panel_html(dir: &Path, p: &PanelDecl) -> Result<String, String> {
    let mut cur = dir.to_path_buf();
    for c in p.entry.split('/') {
        cur.push(c);
        let md = std::fs::symlink_metadata(&cur).map_err(|_| format!("{}: missing", p.entry))?;
        if md.file_type().is_symlink() {
            return Err(format!("{}: a link is never followed", p.entry));
        }
    }
    let md = std::fs::symlink_metadata(&cur).map_err(|_| format!("{}: missing", p.entry))?;
    if !md.is_file() || md.len() as usize > PANEL_MAX_BYTES {
        return Err(format!(
            "{}: not a regular file of at most {PANEL_MAX_BYTES} bytes",
            p.entry
        ));
    }
    let html = std::fs::read_to_string(&cur).map_err(|_| format!("{}: not UTF-8 text", p.entry))?;
    match panel_html_problem(&html) {
        Some(why) => Err(why),
        None => Ok(html),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        for ok in [
            "#fff",
            "#ffcc00",
            "#ffcc0080",
            "oklch(0.8 0.15 200)",
            "rgb(10, 20, 30)",
            "oklch(0.8 0.1 85 / 0.5)",
        ] {
            assert!(valid_color(ok), "{ok}");
        }
        for bad in [
            "red",
            "url(http://x)",
            "var(--bg)",
            "rgb(var(--x))",
            "oklch(0.8 0.1 85); background: red",
            "#12",
            "oklch()",
            "calc(1px)",
            "rgb(1 2 3) !important",
            "oklch(0.8 0.1 85)}",
            "",
        ] {
            assert!(!valid_color(bad), "{bad}");
        }
    }

    /// Ce que « Exporter mes couleurs comme mod » (WebUI, `web/src/lib/colorsMod.ts`) écrit : le serveur doit
    /// l'accepter tel quel, thème et manifeste.
    #[test]
    fn exported_color_mod_is_accepted() {
        let theme = json!({
            "dark": {"bg": "#101820", "field": "#171e26", "accent": "#5fa8ff", "accent-ink": "#5fa8ff", "accent-text": "#1d1f27"},
            "light": {"accent": "#2a55c9", "accent-ink": "#254bb1", "accent-text": "#ffffff"}
        });
        assert_eq!(check_theme(&theme).unwrap(), theme);
        let yaml =
            "name: nuit-bleue\nversion: 1.0.0\ndescription: Palette\nmod:\n  theme: theme.json\n";
        let m = crate::plugins::manifest::parse(yaml, "nuit-bleue", false).expect("manifest");
        assert_eq!(m.name, "nuit-bleue");
        assert_eq!(m.mod_files.theme.as_deref(), Some("theme.json"));
    }

    #[test]
    fn theme() {
        let v = json!({"dark": {"accent": "#33ccff", "bg": "oklch(0.18 0.02 250)"}});
        assert_eq!(check_theme(&v).unwrap(), v);
        for bad in [
            json!({"dark": {"danger": "#f00"}}),
            json!({"dark": {"accent": "url(x)"}}),
            json!({"sepia": {"accent": "#fff"}}),
            json!({"dark": {}}),
            json!([]),
        ] {
            assert!(check_theme(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn status() {
        assert!(check_status(&json!({"template": "{model} · {context_pct}%"})).is_ok());
        assert!(check_status(&json!({"template": "{password}"})).is_err());
        assert!(check_status(&json!({"template": "{model"})).is_err());
        assert!(check_status(&json!({"template": "a}b"})).is_err());
        assert!(check_status(&json!({"template": "<b>{model}</b>"})).is_ok()); // du texte : jamais interprété
        assert!(check_status(&json!({"template": "x\u{0007}"})).is_err());
        assert!(check_status(&json!({})).is_err());
    }

    #[test]
    fn toasts() {
        let ok = json!({"rules": [{"on": "turn_end", "min_seconds": 60, "message": "Terminé"}, {"on": "connection_lost", "message": "Hors ligne"}]});
        let v = check_toasts(&ok).unwrap();
        assert_eq!(v[1]["min_seconds"], 0);
        for bad in [
            json!({"rules": []}),
            json!({"rules": [{"on": "keypress", "message": "x"}]}),
            json!({"rules": [{"on": "connection_lost", "min_seconds": 3, "message": "x"}]}),
            json!({"rules": [{"on": "turn_end", "message": ""}]}),
            json!({"rules": (0..9).map(|_| json!({"on": "turn_end", "message": "x"})).collect::<Vec<_>>()}),
        ] {
            assert!(check_toasts(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn panel_pages_must_be_self_contained() {
        assert!(panel_html_problem("<!doctype html><p id=x></p><script>x.textContent=1</script><style>p{color:red}</style>").is_none());
        for bad in [
            "<script src=\"x.js\"></script>",
            "<img src=\"https://evil.example/p.png\">",
            "<link rel=stylesheet href=a.css>",
            "<IFRAME src=x></IFRAME>",
            "<style>@import 'x.css'</style>",
            "<form action=x></form>",
            "<meta http-equiv=refresh content=0>",
            "<base href=//evil>",
        ] {
            assert!(panel_html_problem(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn a_panel_page_is_read_safely() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("panels")).unwrap();
        std::fs::write(d.path().join("panels/a.html"), "<p>ok</p>").unwrap();
        let decl = |e: &str| PanelDecl {
            id: "a".into(),
            title: "A".into(),
            entry: e.into(),
            data: vec![],
        };
        assert_eq!(
            panel_html(d.path(), &decl("panels/a.html")).unwrap(),
            "<p>ok</p>"
        );
        assert!(panel_html(d.path(), &decl("panels/none.html")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hostname", d.path().join("panels/l.html")).unwrap();
            assert!(panel_html(d.path(), &decl("panels/l.html")).is_err());
            std::os::unix::fs::symlink("/etc", d.path().join("dirlink")).unwrap();
            assert!(panel_html(d.path(), &decl("dirlink/hostname.html")).is_err());
        }
        std::fs::write(d.path().join("big.html"), vec![b'a'; PANEL_MAX_BYTES + 1]).unwrap();
        assert!(panel_html(d.path(), &decl("big.html")).is_err());
    }

    #[test]
    fn a_bad_part_does_not_hide_the_others() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("theme.json"),
            r##"{"dark":{"accent":"#33ccff"}}"##,
        )
        .unwrap();
        std::fs::write(d.path().join("status.json"), r#"{"template":"{nope}"}"#).unwrap();
        let f = ModFiles {
            theme: Some("theme.json".into()),
            status: Some("status.json".into()),
            toasts: Some("absent.json".into()),
            ..Default::default()
        };
        let v = view("nuit", d.path(), &f);
        assert_eq!(v["theme"]["dark"]["accent"], "#33ccff");
        assert!(v["status"].is_null() && v["toasts"].is_null());
        assert_eq!(v["problems"].as_array().unwrap().len(), 2);
        // Un lien symbolique n'est jamais suivi.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hostname", d.path().join("link.json")).unwrap();
            assert!(read_json(d.path(), "link.json").is_err());
        }
    }
}
