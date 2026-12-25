//! `neo acp install zed|jetbrains` : déclare neo dans les réglages d'un éditeur.
//!
//! Le fichier appartient à la personne : seule l'entrée de neo est ajoutée ou remplacée, le reste (commentaires,
//! mise en forme, virgules finales) garde ses octets. Le résultat est relu avant d'être écrit.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::args::{AcpTools, Editor};
use crate::render::{put, Sink};
use crate::{cli_err, CliError, Result};

/// Le nom de l'agent dans l'éditeur.
const NAME: &str = "Neo";
const SECTION: &str = "agent_servers";

/// Ce que l'éditeur lancera.
pub struct Launch {
    pub command: PathBuf,
    pub tools: AcpTools,
    pub profile: Option<String>,
    pub model: Option<String>,
    /// `NEO_HOME`, quand il est posé : l'éditeur ne l'hériterait pas du terminal.
    pub home: Option<String>,
}

impl Launch {
    fn entry(&self, editor: Editor) -> Value {
        let mut args = vec!["acp".to_owned()];
        if self.tools != AcpTools::Auto {
            let v = clap::ValueEnum::to_possible_value(&self.tools);
            let v = v.map_or(String::new(), |v| v.get_name().to_owned());
            args.extend(["--tools".into(), v]);
        }
        for (flag, v) in [("--profile", &self.profile), ("--model", &self.model)] {
            if let Some(v) = v {
                args.extend([flag.to_owned(), v.clone()]);
            }
        }
        let mut e = Map::new();
        if editor == Editor::Zed {
            e.insert("type".into(), json!("custom"));
        }
        e.insert("command".into(), json!(self.command));
        e.insert("args".into(), json!(args));
        if let Some(h) = &self.home {
            e.insert("env".into(), json!({"NEO_HOME": h}));
        }
        Value::Object(e)
    }
}

/// Le fichier de réglages de l'éditeur.
pub fn settings_path(editor: Editor, home: &Path, xdg_config: Option<&Path>) -> PathBuf {
    match editor {
        // On a Mac Zed reads `~/.config` too, whatever XDG_CONFIG_HOME says.
        Editor::Zed => xdg_config
            .filter(|p| p.is_absolute() && !cfg!(target_os = "macos"))
            .map_or_else(|| home.join(".config"), Path::to_path_buf)
            .join("zed/settings.json"),
        Editor::Jetbrains => home.join(".jetbrains/acp.json"),
    }
}

/// `neo` tel que l'éditeur doit l'appeler : le chemin du PATH s'il mène à ce programme (il survit à une mise à
/// jour), sinon ce programme. Toujours absolu : une application lancée du bureau n'a pas le PATH du terminal.
pub fn own_path() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(cli_err)?;
    let real = exe.canonicalize().map_err(cli_err)?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let named = std::env::split_paths(&path)
        .filter(|d| d.is_absolute())
        .map(|d| d.join("neo"))
        .find(|p| p.canonicalize().is_ok_and(|p| p == real));
    Ok(named.unwrap_or(exe))
}

/// Déclare neo dans `file`, ou montre seulement l'entrée (`print`).
pub fn run(editor: Editor, file: &Path, launch: &Launch, print: bool, out: &Sink) -> Result<u8> {
    let entry = launch.entry(editor);
    if print {
        let whole = json!({ SECTION: { NAME: entry } });
        let text = serde_json::to_string_pretty(&whole).map_err(cli_err)?;
        put(out, &format!("{}\n{text}\n", file.display()));
        return Ok(0);
    }
    let before = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(CliError(format!("{}: {e}", file.display()))),
    };
    let after = with_entry(&before, &entry).map_err(|e| {
        CliError(format!(
            "{}: {e}; nothing was changed (`--print` shows what to add by hand)",
            file.display()
        ))
    })?;
    let st = crate::ui::Style::stdout();
    if after == before {
        let t = format!("already declared in {}", file.display());
        put(out, &crate::ui::ok(st, &t));
    } else {
        write(file, &after).map_err(|e| CliError(format!("{}: {e}", file.display())))?;
        let t = format!("{NAME} added to {}", file.display());
        put(out, &crate::ui::ok(st, &t));
    }
    let next = match editor {
        Editor::Zed => "in Zed, open the agent panel, then + and Neo",
        Editor::Jetbrains => "in the AI Chat of the IDE, choose Neo in the list of agents",
    };
    put(out, &format!("  {}\n", st.dim(next)));
    Ok(0)
}

/// Écrit à côté puis renomme ; un lien (dotfiles) reste un lien.
fn write(file: &Path, text: &str) -> std::io::Result<()> {
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d)?;
    }
    let real = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    let tmp = real.with_extension(format!("neo-{}", std::process::id()));
    let done = std::fs::write(&tmp, text)
        .and_then(|()| match std::fs::metadata(&real) {
            Ok(m) => std::fs::set_permissions(&tmp, m.permissions()),
            Err(_) => Ok(()),
        })
        .and_then(|()| std::fs::rename(&tmp, &real));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// `text` avec l'entrée de neo, et rien d'autre de changé.
fn with_entry(text: &str, entry: &Value) -> std::result::Result<String, String> {
    let had = if text.trim().is_empty() {
        json!({})
    } else {
        plain(text)?
    };
    let mut wanted = had.clone();
    let root = wanted.as_object_mut().ok_or("not a JSON object")?;
    let servers = root.entry(SECTION).or_insert_with(|| json!({}));
    let servers = servers
        .as_object_mut()
        .ok_or_else(|| format!("`{SECTION}` is not an object"))?;
    servers.insert(NAME.into(), entry.clone());
    if wanted == had {
        return Ok(text.to_owned());
    }
    let after = if text.trim().is_empty() {
        serde_json::to_string_pretty(&wanted).map_err(|e| e.to_string())? + "\n"
    } else {
        let s = Scan(text.as_bytes());
        let root = s.blank(0);
        match s.member(root, SECTION)? {
            Some((from, _)) => match s.member(from, NAME)? {
                Some((from, to)) => {
                    let new = indented(entry, 4);
                    format!("{}{new}{}", &text[..from], &text[to..])
                }
                None => s.insert(text, from, NAME, &indented(entry, 4), 4),
            },
            None => {
                let section = indented(&json!({ NAME: entry }), 2);
                s.insert(text, root, SECTION, &section, 2)
            }
        }
    };
    // Read back: a file that would not mean exactly this is never written.
    if plain(&after)? != wanted {
        return Err("its form is not one neo can edit safely".into());
    }
    Ok(after)
}

fn indented(v: &Value, by: usize) -> String {
    let t = serde_json::to_string_pretty(v).unwrap_or_default();
    t.replace('\n', &format!("\n{}", " ".repeat(by)))
}

/// Le JSON d'un texte avec commentaires et virgules finales.
fn plain(text: &str) -> std::result::Result<Value, String> {
    let s = Scan(text.as_bytes());
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    loop {
        i = s.blank(i);
        match s.0.get(i) {
            None => break,
            Some(b'"') => {
                let end = s.string(i)?;
                out.extend_from_slice(&s.0[i..end]);
                i = end;
            }
            Some(b',') => {
                i += 1;
                if !matches!(s.0.get(s.blank(i)), Some(b'}' | b']')) {
                    out.push(b',');
                }
            }
            Some(c) => {
                out.push(*c);
                i += 1;
                // Two words must not become one.
                if s.blank(i) != i {
                    out.push(b' ');
                }
            }
        }
    }
    serde_json::from_slice(&out).map_err(|e| format!("not valid JSON ({e})"))
}

/// Des positions dans un texte JSON avec commentaires.
struct Scan<'a>(&'a [u8]);

impl Scan<'_> {
    /// La position après les blancs et les commentaires.
    fn blank(&self, mut i: usize) -> usize {
        loop {
            let rest = &self.0[i.min(self.0.len())..];
            if rest.starts_with(b"//") {
                i += rest.iter().position(|c| *c == b'\n').unwrap_or(rest.len());
            } else if rest.starts_with(b"/*") {
                let end = rest.windows(2).skip(2).position(|w| w == b"*/");
                i += end.map_or(rest.len(), |e| e + 4);
            } else if rest.first().is_some_and(u8::is_ascii_whitespace) {
                i += 1;
            } else if rest.starts_with(b"\xef\xbb\xbf") {
                i += 3;
            } else {
                return i;
            }
        }
    }

    /// La fin de la chaîne qui commence en `i`.
    fn string(&self, mut i: usize) -> std::result::Result<usize, String> {
        i += 1;
        while let Some(c) = self.0.get(i) {
            match c {
                b'\\' => i += 2,
                b'"' => return Ok(i + 1),
                _ => i += 1,
            }
        }
        Err("a string is not closed".into())
    }

    /// La fin de la valeur qui commence en `i`.
    fn value(&self, mut i: usize) -> std::result::Result<usize, String> {
        let mut depth = 0usize;
        loop {
            match self.0.get(i) {
                None => return Err("it ends in the middle of a value".into()),
                Some(b'"') => i = self.string(i)?,
                Some(b'{' | b'[') => {
                    depth += 1;
                    i += 1;
                }
                Some(b'}' | b']') => {
                    depth = depth.saturating_sub(1);
                    i += 1;
                }
                Some(b',' | b':') => i += 1,
                Some(_) => {
                    while self
                        .0
                        .get(i)
                        .is_some_and(|c| !c.is_ascii_whitespace() && !b",]}/".contains(c))
                    {
                        i += 1;
                    }
                }
            }
            if depth == 0 {
                return Ok(i);
            }
            i = self.blank(i);
        }
    }

    /// La valeur de `key` dans l'objet qui commence en `at` : ses bornes. Répétée, c'est la dernière qui compte.
    fn member(&self, at: usize, key: &str) -> std::result::Result<Option<(usize, usize)>, String> {
        if self.0.get(at) != Some(&b'{') {
            return Err("an object was expected".into());
        }
        let mut found = None;
        let mut i = self.blank(at + 1);
        while self.0.get(i) == Some(&b'"') {
            let end = self.string(i)?;
            let name: Option<String> = serde_json::from_slice(&self.0[i..end]).ok();
            i = self.blank(end);
            if self.0.get(i) != Some(&b':') {
                return Err("a `:` is missing".into());
            }
            let from = self.blank(i + 1);
            let to = self.value(from)?;
            if name.as_deref() == Some(key) {
                found = Some((from, to));
            }
            i = self.blank(to);
            if self.0.get(i) == Some(&b',') {
                i = self.blank(i + 1);
            }
        }
        Ok(found)
    }

    /// `text` avec `"key": value` en tête de l'objet qui commence en `at`.
    fn insert(&self, text: &str, at: usize, key: &str, value: &str, indent: usize) -> String {
        let empty = self.0.get(self.blank(at + 1)) == Some(&b'}');
        let pad = " ".repeat(indent);
        let (comma, close) = if empty {
            let only_blank = text[at + 1..].trim_start().starts_with('}');
            let out = " ".repeat(indent - 2);
            (
                "",
                if only_blank {
                    format!("\n{out}")
                } else {
                    String::new()
                },
            )
        } else {
            (",", String::new())
        };
        let mut rest = &text[at + 1..];
        if !close.is_empty() {
            rest = rest.trim_start();
        }
        format!(
            "{}\n{pad}\"{key}\": {value}{comma}{close}{rest}",
            &text[..=at]
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch() -> Launch {
        Launch {
            command: "/usr/bin/neo".into(),
            tools: AcpTools::Auto,
            profile: None,
            model: None,
            home: None,
        }
    }

    fn zed() -> Value {
        launch().entry(Editor::Zed)
    }

    #[test]
    fn the_rest_of_the_file_keeps_its_bytes() {
        let text =
            "// mine\n{\n  \"theme\": \"One\", // \"agent_servers\": {}\n  \"list\": [1, 2,],\n}\n";
        let t = with_entry(text, &zed()).unwrap();
        for line in text.lines() {
            assert!(t.contains(line), "{line} is gone:\n{t}");
        }
        assert_eq!(plain(&t).unwrap()[SECTION][NAME], zed());
        // Again: nothing to do.
        assert_eq!(with_entry(&t, &zed()).unwrap(), t);
    }

    #[test]
    fn an_entry_is_added_next_to_others_or_replaced() {
        let text = r#"{"agent_servers": {"Other": {"command": "x"}}, "a": 1}"#;
        let t = with_entry(text, &zed()).unwrap();
        let v = plain(&t).unwrap();
        assert_eq!(v[SECTION]["Other"]["command"], "x");
        assert_eq!(v[SECTION][NAME]["type"], "custom");
        let mut l = launch();
        l.tools = AcpTools::Sandbox;
        l.model = Some("big".into());
        l.home = Some("/h".into());
        let t = with_entry(&t, &l.entry(Editor::Jetbrains)).unwrap();
        let v = plain(&t).unwrap();
        assert_eq!(
            v[SECTION][NAME],
            json!({"command": "/usr/bin/neo", "args": ["acp", "--tools", "sandbox", "--model", "big"],
                "env": {"NEO_HOME": "/h"}})
        );
        assert_eq!(
            (&v["a"], &v[SECTION]["Other"]["command"]),
            (&json!(1), &json!("x"))
        );
    }

    #[test]
    fn empty_files_and_empty_objects() {
        for text in [
            "",
            "\n",
            "{}",
            "{ }",
            "{\n}\n",
            "{ /* c */ }",
            "{\"agent_servers\": {}}",
            "{\"agent_servers\": {\n  // none\n}}",
        ] {
            let t = with_entry(text, &zed()).unwrap_or_else(|e| panic!("{text:?}: {e}"));
            assert_eq!(
                plain(&t).unwrap(),
                json!({SECTION: {NAME: zed()}}),
                "{text:?}"
            );
        }
        assert_eq!(
            with_entry("{}", &json!(1)).unwrap(),
            "{\n  \"agent_servers\": {\n    \"Neo\": 1\n  }\n}"
        );
    }

    #[test]
    fn a_file_that_cannot_be_read_is_refused() {
        for text in [
            "{",
            "[]",
            "{\"a\" 1}",
            "{\"agent_servers\": []}",
            "{\"a\": \"x}",
            "nope",
        ] {
            assert!(with_entry(text, &zed()).is_err(), "{text:?}");
        }
    }

    #[test]
    fn the_file_is_written_through_a_link() {
        let d = tempfile::tempdir().unwrap();
        let real = d.path().join("dotfiles.json");
        std::fs::write(&real, "{}").unwrap();
        let link = settings_path(Editor::Zed, d.path(), None);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let out = crate::render::sink(std::io::sink());
        assert_eq!(run(Editor::Zed, &link, &launch(), true, &out).unwrap(), 0);
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "{}");
        run(Editor::Zed, &link, &launch(), false, &out).unwrap();
        assert!(link.symlink_metadata().unwrap().is_symlink());
        assert!(std::fs::read_to_string(&real).unwrap().contains(NAME));
        // A folder that does not exist yet.
        let new = settings_path(Editor::Jetbrains, &d.path().join("new"), None);
        run(Editor::Jetbrains, &new, &launch(), false, &out).unwrap();
        assert!(plain(&std::fs::read_to_string(new).unwrap()).is_ok());
    }
}
