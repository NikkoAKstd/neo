//! Custom commands: `deploy.md` in a `commands/` folder is `/deploy`.
//!
//! The file is the message sent to the model, with an optional front matter (`description`, `argument-hint`).
//! `$ARGUMENTS` is what was typed after the name, `$1` to `$9` its words (quotes keep several together). Nothing is
//! executed and no other variable is read.
//!
//! The turn keeps the line that was typed, then [`MARK`] and the text of the command: the title, the history and
//! the page show what the person wrote, the model gets both.

use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::skills::frontmatter::{first_body_line, split};
use crate::skills::preprocess::CORE_COMMANDS;
use crate::skills::read_regular;

/// The folder of commands, in the data folder and (as `.neo/commands`) in a project.
pub const DIR: &str = "commands";
/// Largest file.
pub const MAX_BYTES: usize = 64 * 1024;
/// Commands read in a folder.
pub const MAX_COMMANDS: usize = 200;
const MAX_NAME: usize = 40;
const MAX_DESCRIPTION: usize = 200;
const MAX_HINT: usize = 80;
/// Largest message a command makes.
const MAX_MESSAGE: usize = 256 * 1024;

/// What opens the text of a command in a message.
const MARK: &str = "[command: ";
/// What a terminal, an editor or the page puts after the text of a message.
const ADDED: [&str; 7] = [
    MARK,
    "[file: ",
    "[folder: ",
    "[FILES FROM A CHAT",
    "[Attached image: ",
    "[Attached file: ",
    "[Commands I ran myself ",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    pub description: String,
    /// The arguments expected, for the menus (`<environment>`).
    pub hint: String,
    /// The whole file.
    pub text: String,
}

#[derive(Debug, Default, Deserialize)]
struct Header {
    description: Option<String>,
    #[serde(rename = "argument-hint", alias = "argument_hint")]
    hint: Option<String>,
}

/// A message, cut into what the person wrote and what was put after it.
pub fn typed(text: &str) -> (&str, &str) {
    let end = text
        .match_indices('\n')
        .map(|(i, _)| i)
        .find(|i| ADDED.iter().any(|a| text[i + 1..].starts_with(a)));
    match text.split_at(end.unwrap_or(text.len())) {
        (written, _) if written.trim().is_empty() => (text, ""),
        cut => cut,
    }
}

/// Is `name` one a command can have? The reason when it is not.
pub fn check_name(name: &str) -> Result<(), String> {
    let ok = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    if name.is_empty()
        || name.len() > MAX_NAME
        || !name.bytes().all(ok)
        || !name.as_bytes()[0].is_ascii_lowercase()
    {
        return Err(format!(
            "a command name is 1 to {MAX_NAME} lowercase letters, digits and dashes, and starts with a letter"
        ));
    }
    if CORE_COMMANDS.contains(&name) {
        return Err(format!("/{name} is a command of neo"));
    }
    Ok(())
}

fn line(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    flat.trim().chars().take(max).collect()
}

/// Reads the text of a command file.
pub fn parse(name: &str, text: &str) -> Result<Command, String> {
    check_name(name)?;
    if text.len() > MAX_BYTES {
        return Err(format!("the command is larger than {MAX_BYTES} bytes"));
    }
    let (header, body) = split::<Header>(text)?;
    if body.trim().is_empty() {
        return Err("the command has no text".into());
    }
    let description = header
        .description
        .filter(|d| !d.trim().is_empty())
        .or_else(|| first_body_line(body))
        .unwrap_or_default();
    Ok(Command {
        name: name.to_owned(),
        description: line(&description, MAX_DESCRIPTION),
        hint: line(&header.hint.unwrap_or_default(), MAX_HINT),
        text: text.to_owned(),
    })
}

/// The commands of a folder, by name. A file that cannot be a command is in the second list, with the reason.
/// Links are not followed.
pub fn load(dir: &Path) -> (Vec<Command>, Vec<(String, String)>) {
    let (mut found, mut refused) = (Vec::new(), Vec::new());
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return (found, refused);
    }
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|n| Some(n.strip_suffix(".md")?.to_owned()))
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort();
    names.truncate(MAX_COMMANDS);
    for name in names {
        let read = read_regular(&dir.join(format!("{name}.md")), MAX_BYTES)
            .map_err(|_| "not a readable text file of at most 64 KiB".to_owned())
            .and_then(|t| parse(&name, &t));
        match read {
            Ok(c) => found.push(c),
            Err(why) => refused.push((line(&name, MAX_NAME), why)),
        }
    }
    (found, refused)
}

/// Writes a command in `dir`, in place of the one of the same name.
pub fn save(dir: &Path, name: &str, text: &str) -> Result<Command, String> {
    let command = parse(name, text)?;
    let failed = |e: std::io::Error| format!("the command could not be written: {e}");
    let path = dir.join(format!("{name}.md"));
    if !path.exists() && load(dir).0.len() >= MAX_COMMANDS {
        return Err(format!("there are already {MAX_COMMANDS} commands"));
    }
    fs::create_dir_all(dir).map_err(failed)?;
    let part = dir.join(format!(".{name}.md.part"));
    fs::write(&part, text)
        .and_then(|()| fs::rename(&part, &path))
        .map_err(failed)?;
    Ok(command)
}

/// Removes a command; `false`: there was none of that name.
pub fn remove(dir: &Path, name: &str) -> Result<bool, String> {
    check_name(name)?;
    match fs::remove_file(dir.join(format!("{name}.md"))) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("the command could not be removed: {e}")),
    }
}

/// The name a message starts with (`/name …`), as commands are named. `None` too for the message a command already
/// made (one that is sent again).
pub fn called(text: &str) -> Option<String> {
    if typed(text).1.trim_start().starts_with(MARK) {
        return None;
    }
    let name = text
        .trim_start()
        .strip_prefix('/')?
        .split_whitespace()
        .next()?;
    Some(name.replace('_', "-").to_lowercase())
}

/// The words of the arguments; quotes keep several together.
fn words(args: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let (mut quote, mut open) = (None, false);
    for c in args.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            None if (c == '"' || c == '\'') && !open => {
                quote = Some(c);
                open = true;
                out.push(String::new());
            }
            None if c.is_whitespace() => open = false,
            _ => {
                if !open {
                    out.push(String::new());
                    open = true;
                }
                if let Some(w) = out.last_mut() {
                    w.push(c);
                }
            }
        }
    }
    out
}

/// Puts the arguments in the text, in one pass: an argument is never read again. The boolean: was there a place for
/// them?
fn fill(body: &str, args: &str) -> (String, bool) {
    let words = words(args);
    let (mut out, mut rest, mut used) = (String::with_capacity(body.len()), body, false);
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let mut next = after.chars();
        let digit = next.next().and_then(|c| c.to_digit(10)).filter(|d| *d > 0);
        if let Some(tail) = after.strip_prefix("ARGUMENTS") {
            out.push_str(args);
            (rest, used) = (tail, true);
        } else if let Some(d) = digit.filter(|_| !next.next().is_some_and(|c| c.is_ascii_digit())) {
            out.push_str(words.get(d as usize - 1).map_or("", String::as_str));
            (rest, used) = (&after[1..], true);
        } else {
            out.push('$');
            rest = after;
        }
    }
    out.push_str(rest);
    (out, used)
}

/// The message of `text` (`/name arguments`, then what was put after it) when it calls one of `commands`. `None`
/// when it does not or when it would be too large.
pub fn expand(commands: &[Command], text: &str) -> Option<String> {
    let name = called(text)?;
    let (written, added) = typed(text);
    let command = commands.iter().find(|c| c.name == name)?;
    let (_, body) = split::<Header>(&command.text).ok()?;
    let written = written.trim();
    let args = written
        .split_once(char::is_whitespace)
        .map_or("", |(_, a)| a.trim());
    let (mut body, used) = fill(body.trim(), args);
    if !used && !args.is_empty() {
        body.push_str(&format!("\n\nArguments: {args}"));
    }
    let added = added.trim();
    let gap = if added.is_empty() { "" } else { "\n\n" };
    let message = format!("{written}\n\n{MARK}{name}]\n{body}{gap}{added}");
    (message.len() <= MAX_MESSAGE).then_some(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(name: &str, text: &str) -> Vec<Command> {
        vec![parse(name, text).unwrap()]
    }

    #[test]
    fn the_arguments_take_their_place_once() {
        let c = all(
            "deploy",
            "---\ndescription: Ship it\nargument-hint: <env>\n---\nDeploy to $1 ($2), all: $ARGUMENTS. Costs $10 or $x.\n",
        );
        assert_eq!((&*c[0].description, &*c[0].hint), ("Ship it", "<env>"));
        assert_eq!(
            expand(&c, "/deploy prod \"the $1 blue\"").unwrap(),
            "/deploy prod \"the $1 blue\"\n\n[command: deploy]\nDeploy to prod (the $1 blue), all: prod \"the $1 \
             blue\". Costs $10 or $x."
        );
    }

    #[test]
    fn arguments_without_a_place_come_after_the_text() {
        let c = all("ship", "Ship it, don't ask.");
        assert_eq!(c[0].description, "Ship it, don't ask.");
        assert_eq!(
            expand(&c, "  /SHIP now\n\n[file: a.md]\nun").unwrap(),
            "/SHIP now\n\n[command: ship]\nShip it, don't ask.\n\nArguments: now\n\n[file: a.md]\nun"
        );
        assert!(expand(&c, "/ship").unwrap().ends_with("don't ask."));
        for not in ["ship", "/shipping", "/ship/now", "a /ship", "/"] {
            assert_eq!(expand(&c, not), None, "{not}");
        }
        let once = expand(&c, "/ship now").unwrap();
        assert_eq!(expand(&c, &once), None);
    }

    #[test]
    fn a_folder_gives_its_commands_and_says_what_it_refused() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join(DIR);
        assert_eq!(load(&dir), (vec![], vec![]));
        save(&dir, "b", "Do b.").unwrap();
        save(&dir, "a", "Do a.").unwrap();
        save(&dir, "a", "Do a again.").unwrap();
        for (n, t) in [
            ("help", "x"),
            ("Bad name", "x"),
            ("empty", "---\ndescription: x\n---\n"),
            ("open", "---\na: b"),
        ] {
            fs::write(dir.join(format!("{n}.md")), t).unwrap();
        }
        fs::write(dir.join("notes.txt"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hostname", dir.join("link.md")).unwrap();
        let (found, refused) = load(&dir);
        let names: Vec<_> = found.iter().map(|c| (&*c.name, &*c.text)).collect();
        assert_eq!(names, [("a", "Do a again."), ("b", "Do b.")]);
        let mut why: Vec<_> = refused.iter().map(|(n, _)| &**n).collect();
        why.retain(|n| *n != "link");
        assert_eq!(why, ["Bad name", "empty", "help", "open"]);
        assert_eq!(remove(&dir, "a"), Ok(true));
        assert_eq!(remove(&dir, "a"), Ok(false));
        for bad in ["../a", "", "A", "new", "-a", "a/b"] {
            assert!(
                save(&dir, bad, "x").is_err() && remove(&dir, bad).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn what_is_put_after_a_message_is_not_what_was_typed() {
        assert_eq!(
            typed("why?\n\n[Commands I ran myself in /x"),
            ("why?\n", "\n[Commands I ran myself in /x")
        );
        assert_eq!(typed("un [file: a] dans\nla phrase").1, "");
        assert_eq!(typed("\n[file: a.md]"), ("\n[file: a.md]", ""));
    }
}
