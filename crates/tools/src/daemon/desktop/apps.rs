//! The programs the isolated desktop can start: those installed with a menu entry (`*.desktop`), terminals excepted.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Where the menu entries of a system are.
pub const FOLDERS: [&str; 3] = [
    "/usr/share/applications",
    "/usr/local/share/applications",
    "/var/lib/flatpak/exports/share/applications",
];
const FILE_MAX: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    /// The name of its file, without `.desktop`.
    pub id: String,
    pub name: String,
    pub about: String,
    /// The words of its command, field codes included.
    command: Vec<String>,
}

/// The words of an `Exec` line. `None` when its quotes are not closed.
fn words(line: &str) -> Option<Vec<String>> {
    let (mut out, mut word, mut quoted, mut some) = (Vec::new(), String::new(), false, false);
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                some = true;
            }
            '\\' if quoted => word.push(chars.next()?),
            ' ' | '\t' if !quoted => {
                if some {
                    out.push(std::mem::take(&mut word));
                    some = false;
                }
            }
            c => {
                word.push(c);
                some = true;
            }
        }
    }
    if some {
        out.push(word);
    }
    (!quoted && !out.is_empty()).then_some(out)
}

/// The program a word names, if it is installed.
fn installed(word: &str, path: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runs = |p: PathBuf| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if word.starts_with('/') {
        return runs(word.into());
    }
    !word.contains('/') && path.split(':').any(|d| runs(Path::new(d).join(word)))
}

fn parse(id: &str, text: &str, path: &str) -> Option<App> {
    let mut keys = BTreeMap::new();
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[Desktop Entry]";
        } else if inside && !line.starts_with('#') {
            if let Some((k, v)) = line.split_once('=') {
                keys.entry(k.trim()).or_insert(v.trim());
            }
        }
    }
    let get = |k: &str| keys.get(k).copied().unwrap_or("");
    if get("Type") != "Application"
        || ["NoDisplay", "Hidden", "Terminal"]
            .iter()
            .any(|k| get(k) == "true")
        || get("Categories")
            .split(';')
            .any(|c| c == "TerminalEmulator")
    {
        return None;
    }
    let exec = get("Exec").replace("\\\\", "\\");
    let command = words(&exec)?;
    let program = Some(get("TryExec")).filter(|t| !t.is_empty());
    if !installed(program.unwrap_or(&command[0]), path) || !installed(&command[0], path) {
        return None;
    }
    let clean = |s: &str, max: usize| -> String {
        s.chars().filter(|c| !c.is_control()).take(max).collect()
    };
    Some(App {
        id: clean(id, 100),
        name: clean(get("Name"), 80),
        about: clean(get("Comment"), 120),
        command,
    })
}

/// The programs of `folders`, by name.
pub fn list(folders: &[PathBuf], path: &str) -> Vec<App> {
    let mut found: BTreeMap<String, App> = BTreeMap::new();
    for e in folders
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|d| d.flatten())
    {
        let file = e.path();
        let id = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if file.extension().is_none_or(|x| x != "desktop")
            || std::fs::metadata(&file).map_or(true, |m| m.len() > FILE_MAX)
        {
            continue;
        }
        let app = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| parse(id, &t, path));
        if let Some(a) = app {
            found.entry(a.id.clone()).or_insert(a);
        }
    }
    let mut all: Vec<App> = found.into_values().collect();
    all.sort_by_key(|a| (a.name.to_lowercase(), a.id.clone()));
    all
}

/// The program `wanted` names: its id or its name, else the only one whose name or id holds it.
pub fn find<'a>(apps: &'a [App], wanted: &str) -> Result<&'a App, String> {
    let w = wanted.trim().to_lowercase();
    if let Some(a) = apps
        .iter()
        .find(|a| a.id.to_lowercase() == w || a.name.to_lowercase() == w)
    {
        return Ok(a);
    }
    let near: Vec<&App> = apps
        .iter()
        .filter(|a| {
            !w.is_empty()
                && (a.id.to_lowercase().contains(&w) || a.name.to_lowercase().contains(&w))
        })
        .collect();
    match near[..] {
        [one] => Ok(one),
        [] => Err(format!(
            "no program {wanted:?} on this desktop (action \"apps\" lists them)"
        )),
        _ => Err(format!(
            "several programs match {wanted:?}: {}",
            near.iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

impl App {
    /// Its command, on `file` when it takes one. `Err` when it cannot.
    pub fn command(&self, file: Option<&str>) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        let mut used = file.is_none();
        for w in &self.command {
            match w.as_str() {
                "%f" | "%F" | "%u" | "%U" => {
                    if let Some(f) = file {
                        out.push(f.to_string());
                        used = true;
                    }
                }
                // The name, the icon and the file of the entry: for launchers that show them.
                "%i" | "%c" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
                w => out.push(w.replace("%%", "%")),
            }
        }
        if used {
            Ok(out)
        } else {
            Err(format!("{} does not open files", self.name))
        }
    }

    /// Chromium and its family need options of their own.
    pub fn is_chromium(&self) -> bool {
        let program = self.command[0].rsplit('/').next().unwrap_or("");
        ["chromium", "google-chrome", "chrome"]
            .iter()
            .any(|n| program.starts_with(n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH: &str = "/usr/bin:/bin";

    fn entry(more: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName=Sheet\nComment=Tables\n{more}\n[Desktop Action x]\nExec=/bin/false\n")
    }

    #[test]
    fn menu_entries_give_commands() {
        let a = parse("sheet", &entry("Exec=sh -c \"echo \\\\$1\" 100%% %U"), PATH).unwrap();
        assert_eq!((a.name.as_str(), a.about.as_str()), ("Sheet", "Tables"));
        assert_eq!(a.command(None).unwrap(), ["sh", "-c", "echo $1", "100%"]);
        assert_eq!(a.command(Some("./a b.csv")).unwrap()[4], "./a b.csv");
        let no_file = parse("x", &entry("Exec=sh"), PATH).unwrap();
        assert!(no_file.command(Some("a")).is_err());
    }

    #[test]
    fn terminals_and_missing_programs_are_not_offered() {
        for bad in [
            "Exec=sh\nCategories=System;TerminalEmulator;",
            "Exec=sh\nTerminal=true",
            "Exec=sh\nNoDisplay=true",
            "Exec=/nowhere/app",
            "Exec=sh\nTryExec=no-such-program",
            "Exec=../sh",
            "Exec=sh \"open",
            "Name=again",
        ] {
            assert_eq!(parse("x", &entry(bad), PATH), None, "{bad}");
        }
    }

    #[test]
    fn a_program_is_found_by_its_name() {
        let app = |id: &str, name: &str| App {
            id: id.into(),
            name: name.into(),
            about: String::new(),
            command: vec!["sh".into()],
        };
        let all = [
            app("libreoffice-calc", "LibreOffice Calc"),
            app("libreoffice-writer", "LibreOffice Writer"),
        ];
        assert_eq!(
            find(&all, "libreoffice CALC").unwrap().id,
            "libreoffice-calc"
        );
        assert_eq!(find(&all, "writer").unwrap().id, "libreoffice-writer");
        assert!(find(&all, "libre")
            .unwrap_err()
            .contains("libreoffice-calc, libreoffice-writer"));
        assert!(find(&all, "gimp").is_err() && find(&all, " ").is_err());
    }
}
