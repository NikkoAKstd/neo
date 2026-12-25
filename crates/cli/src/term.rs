//! Le terminal : lecture de lignes (éditeur de ligne sur un TTY, lecture simple sinon) et
//! messages sur stderr. Un trait, pour que les tests scriptent les réponses.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Résultat d'un menu à flèches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Chosen(usize),
    Cancelled,
    /// Pas de menu interactif ici : l'appelant pose la question autrement (numéros).
    Unsupported,
}

/// Ce que l'utilisateur a fait à l'invite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Line(String),
    /// Ctrl-C à l'invite : on efface la ligne et on continue (au menu principal).
    Interrupted,
    /// Ctrl-D ou fin du flux : on quitte.
    Eof,
}

#[async_trait::async_trait]
pub trait Terminal: Send + Sync {
    /// L'entrée est un terminal (on peut interroger l'utilisateur).
    fn interactive(&self) -> bool;
    /// Lit une ligne. `history` : la mémoriser pour les flèches (invite principale seulement).
    async fn read_line(&self, prompt: &str, history: bool) -> Input;
    /// Écrit un message sur stderr (cartes d'approbation, questions).
    fn say(&self, text: &str);
    /// Ce que Tab complète à l'invite principale (`/help`, `/model fast`…).
    fn set_completions(&self, _words: Vec<String>) {}
    /// Un menu à flèches (↑/↓, chiffres, Entrée, Échap). `Unsupported` hors terminal.
    async fn select(&self, _items: &[String], _default: usize, _st: crate::ui::Style) -> Pick {
        Pick::Unsupported
    }
    /// A list narrowed by typing (`/code`). `Unsupported` without an interactive terminal.
    async fn find(
        &self,
        _finder: crate::finder::Finder,
        _st: crate::ui::Style,
    ) -> crate::finder::Found {
        crate::finder::Found::Unsupported
    }
    /// The effort selector (`/effort`), animated. `Unsupported` without an interactive terminal.
    async fn dial(&self, _dial: crate::dial::Dial, _st: crate::ui::Style) -> crate::dial::Dialed {
        crate::dial::Dialed::Unsupported
    }
    /// The shower that greets the fan-out mode; nothing without an interactive terminal.
    async fn shower(&self, _st: crate::ui::Style) {}
    /// Opens a page in the browser of the person; `false`: there is none on this machine.
    fn browse(&self, _url: &str) -> bool {
        false
    }
    /// Lit une saisie secrète (clé d'API) sans l'afficher quand le terminal le permet.
    async fn read_secret(&self, prompt: &str) -> Input {
        self.read_line(prompt, false).await
    }
}

/// La complétion par Tab : les commandes `/…` qui commencent comme la ligne, et les fichiers après `@`.
#[derive(Default)]
struct Words {
    words: Vec<String>,
    files: bool,
}

/// Les mots de `words` que `line` commence (toutes les commandes pour `/` seul) ; rien pour un message.
pub fn completions(words: &[String], line: &str) -> Vec<String> {
    if !line.starts_with('/') {
        return Vec::new();
    }
    words
        .iter()
        .filter(|w| w.starts_with(line))
        .cloned()
        .collect()
}

impl rustyline::completion::Completer for Words {
    type Candidate = rustyline::completion::Pair;
    fn complete(
        &self,
        line: &str,
        pos: usize,
        _: &rustyline::Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Self::Candidate>)> {
        use rustyline::completion::Pair;
        let before = line.get(..pos).unwrap_or(line);
        if self.files {
            let dir = std::env::current_dir().unwrap_or_default();
            if let Some((at, found)) = crate::input::complete(before, &dir) {
                let pairs = found.into_iter().map(|n| Pair {
                    display: n.shown,
                    replacement: n.typed,
                });
                return Ok((at, pairs.collect()));
            }
        }
        let words = completions(&self.words, before).into_iter();
        let pairs = words.map(|w| Pair {
            display: w.clone(),
            replacement: w,
        });
        Ok((0, pairs.collect()))
    }
}
impl rustyline::hint::Hinter for Words {
    type Hint = String;
}
impl rustyline::highlight::Highlighter for Words {}
impl rustyline::validate::Validator for Words {}
impl rustyline::Helper for Words {}

type LineEditor = rustyline::Editor<Words, rustyline::history::DefaultHistory>;

fn new_editor() -> Option<LineEditor> {
    let config = rustyline::Config::builder()
        .completion_type(rustyline::CompletionType::List)
        .build();
    let mut ed = LineEditor::with_config(config).ok()?;
    ed.set_helper(Some(Words::default()));
    Some(ed)
}

/// Lignes gardées d'une session à l'autre.
const HISTORY_LINES: usize = 1000;

/// Une entrée par ligne du fichier : un retour à la ligne collé s'y écrit `\n`.
fn escape(line: &str) -> String {
    line.replace('\\', "\\\\").replace('\n', "\\n")
}

fn unescape(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut it = line.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.next() {
                Some('n') => out.push('\n'),
                Some(o) => out.push(o),
                None => out.push('\\'),
            },
            c => out.push(c),
        }
    }
    out
}

/// Les dernières lignes tapées, de la plus ancienne à la plus récente ; un fichier trop long est raccourci.
fn load_history(path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let kept = &all[all.len().saturating_sub(HISTORY_LINES)..];
    if all.len() > 2 * HISTORY_LINES {
        let _ = write_history(path, &format!("{}\n", kept.join("\n")), false);
    }
    kept.iter().map(|l| unescape(l)).collect()
}

/// Lisible par son seul propriétaire : on y tape parfois ce qu'on ne devrait pas.
fn write_history(path: &Path, text: &str, append: bool) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(append).write(true).truncate(!append);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)?.write_all(text.as_bytes())
}

/// Le vrai terminal.
pub struct StdTerminal {
    tty: bool,
    /// Où l'historique de saisie est gardé ; `None` : le temps de la session seulement.
    history: Option<PathBuf>,
    editor: Arc<Mutex<Option<LineEditor>>>,
    words: Arc<Mutex<Vec<String>>>,
    /// Une lecture dont plus personne n'attend la réponse (une approbation expirée) : elle tient encore le
    /// clavier, la question suivante la reprend au lieu de perdre la première ligne tapée.
    pending: tokio::sync::Mutex<Option<tokio::task::JoinHandle<Input>>>,
}

impl Default for StdTerminal {
    fn default() -> Self {
        StdTerminal::new()
    }
}

impl StdTerminal {
    pub fn new() -> StdTerminal {
        StdTerminal {
            tty: std::io::stdin().is_terminal(),
            history: None,
            editor: Arc::default(),
            words: Arc::default(),
            pending: tokio::sync::Mutex::new(None),
        }
    }

    /// Retrouve (flèche haut) ce qui a été tapé dans les sessions précédentes.
    pub fn with_history(mut self, path: PathBuf) -> StdTerminal {
        self.history = Some(path);
        self
    }
}

#[async_trait::async_trait]
impl Terminal for StdTerminal {
    fn interactive(&self) -> bool {
        self.tty
    }

    fn browse(&self, url: &str) -> bool {
        let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        if set("SSH_CONNECTION") || set("SSH_TTY") {
            return false;
        }
        let program = if cfg!(target_os = "macos") {
            "open"
        } else if set("WSL_DISTRO_NAME") {
            "wslview"
        } else if set("DISPLAY") || set("WAYLAND_DISPLAY") {
            "xdg-open"
        } else {
            return false;
        };
        let quiet = std::process::Stdio::null;
        std::process::Command::new(program)
            .arg(url)
            .stdin(quiet())
            .stdout(quiet())
            .stderr(quiet())
            .spawn()
            .is_ok()
    }

    async fn read_line(&self, prompt: &str, history: bool) -> Input {
        let mut slot = self.pending.lock().await;
        // Déjà répondue : c'était l'ancienne question, sa réponse ne vaut pas pour celle-ci.
        if slot.as_ref().is_some_and(|h| h.is_finished()) {
            *slot = None;
        }
        if let Some(read) = slot.as_mut() {
            self.say(&format!("\r\n{prompt}"));
            let got = read.await.unwrap_or(Input::Eof);
            *slot = None;
            return got;
        }
        let prompt = prompt.to_owned();
        let tty = self.tty;
        let editor = self.editor.clone();
        let words = self.words.clone();
        let file = self.history.clone();
        let read = slot.insert(tokio::task::spawn_blocking(move || {
            if tty {
                let mut guard = editor.lock().unwrap_or_else(|p| p.into_inner());
                if guard.is_none() {
                    *guard = new_editor();
                    if let (Some(ed), Some(p)) = (guard.as_mut(), &file) {
                        for l in load_history(p) {
                            let _ = ed.add_history_entry(l);
                        }
                    }
                }
                let Some(ed) = guard.as_mut() else {
                    return read_plain(&prompt);
                };
                if let Some(h) = ed.helper_mut() {
                    h.files = history;
                    h.words = if history {
                        words.lock().unwrap_or_else(|p| p.into_inner()).clone()
                    } else {
                        Vec::new()
                    };
                }
                match ed.readline(&prompt) {
                    Ok(line) => {
                        if history && !line.trim().is_empty() {
                            let new = ed.add_history_entry(line.as_str()).unwrap_or(false);
                            // Une ligne qui commence par une espace n'est pas gardée, comme dans un shell.
                            if let Some(p) = file.filter(|_| new && !line.starts_with(' ')) {
                                let _ = write_history(&p, &format!("{}\n", escape(&line)), true);
                            }
                        }
                        Input::Line(line)
                    }
                    Err(rustyline::error::ReadlineError::Interrupted) => Input::Interrupted,
                    Err(_) => Input::Eof,
                }
            } else {
                read_plain("")
            }
        }));
        // Abandonnée ici (délai, Ctrl-C), la lecture reste dans `pending`.
        let got = read.await.unwrap_or(Input::Eof);
        *slot = None;
        got
    }

    fn set_completions(&self, list: Vec<String>) {
        *self.words.lock().unwrap_or_else(|p| p.into_inner()) = list;
    }

    fn say(&self, text: &str) {
        let mut e = std::io::stderr().lock();
        let _ = e.write_all(text.as_bytes());
        let _ = e.flush();
    }

    async fn select(&self, items: &[String], default: usize, st: crate::ui::Style) -> Pick {
        if !self.tty || items.is_empty() {
            return Pick::Unsupported;
        }
        let items = items.to_vec();
        let read = tokio::task::spawn_blocking(move || menu(&items, default, st));
        read.await.unwrap_or(Pick::Cancelled)
    }

    async fn find(
        &self,
        finder: crate::finder::Finder,
        st: crate::ui::Style,
    ) -> crate::finder::Found {
        if !self.tty || !std::io::stderr().is_terminal() {
            return crate::finder::Found::Unsupported;
        }
        tokio::task::spawn_blocking(move || crate::finder::run(finder, st))
            .await
            .unwrap_or(crate::finder::Found::Cancelled)
    }

    async fn dial(&self, dial: crate::dial::Dial, st: crate::ui::Style) -> crate::dial::Dialed {
        if !self.tty || !std::io::stderr().is_terminal() {
            return crate::dial::Dialed::Unsupported;
        }
        tokio::task::spawn_blocking(move || crate::dial::run(dial, st))
            .await
            .unwrap_or(crate::dial::Dialed::Cancelled)
    }

    async fn shower(&self, st: crate::ui::Style) {
        if self.tty && std::io::stderr().is_terminal() {
            let _ = tokio::task::spawn_blocking(move || crate::dial::shower(st)).await;
        }
    }

    async fn read_secret(&self, prompt: &str) -> Input {
        if !self.tty {
            return read_plain("");
        }
        let prompt = prompt.to_owned();
        let read = tokio::task::spawn_blocking(move || {
            use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
            {
                let mut e = std::io::stderr().lock();
                let _ = e.write_all(prompt.as_bytes());
                let _ = e.flush();
            }
            // Mode brut : rien ne s'affiche, et Ctrl-C nous arrive comme une touche (tuer le processus au
            // milieu laisserait le terminal sans écho).
            if enable_raw_mode().is_err() {
                return read_plain("");
            }
            let line = secret_keys(|| crossterm::event::read().ok());
            let _ = disable_raw_mode();
            let mut e = std::io::stderr().lock();
            let _ = e.write_all(b"\n");
            line
        });
        read.await.unwrap_or(Input::Eof)
    }
}

/// Une ligne lue touche par touche, sans rien afficher.
fn secret_keys(mut next: impl FnMut() -> Option<crossterm::event::Event>) -> Input {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
    let mut line = String::new();
    loop {
        let k = match next() {
            Some(Event::Key(k)) if k.kind != KeyEventKind::Release => k,
            Some(_) => continue,
            None => return Input::Eof,
        };
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Enter => return Input::Line(line),
            // Ctrl-J : le saut de ligne d'un texte collé.
            KeyCode::Char('j') if ctrl => return Input::Line(line),
            KeyCode::Char('c') if ctrl => return Input::Interrupted,
            KeyCode::Char('d') if ctrl && line.is_empty() => return Input::Eof,
            KeyCode::Char('u') if ctrl => line.clear(),
            KeyCode::Backspace => {
                line.pop();
            }
            KeyCode::Char(c) if !ctrl => line.push(c),
            _ => {}
        }
    }
}

fn read_plain(prompt: &str) -> Input {
    if !prompt.is_empty() {
        let mut e = std::io::stderr().lock();
        let _ = e.write_all(prompt.as_bytes());
        let _ = e.flush();
    }
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => Input::Eof,
        Ok(_) => Input::Line(line.trim_end_matches(['\n', '\r']).to_owned()),
    }
}

/// Dessine le menu (une ligne par choix + l'aide) ; `redraw` remonte d'abord sur le dessin précédent.
fn draw_menu(items: &[String], sel: usize, st: crate::ui::Style, redraw: bool) {
    // Une ligne par choix, toujours : repliée, elle décalerait tout le dessin suivant.
    let width = crossterm::terminal::size().map_or(80, |(w, _)| usize::from(w));
    let room = width.saturating_sub(7).max(10);
    let mut e = std::io::stderr().lock();
    let mut out = String::new();
    if redraw {
        out.push_str(&format!("\x1b[{}A", items.len() + 1));
    }
    for (i, it) in items.iter().enumerate() {
        let it = &crate::util::truncate(it, room);
        let line = if i == sel {
            format!("   {} {}", st.accent(st.g_on()), st.bold(it))
        } else {
            format!("   {} {it}", st.dim(st.g_off()))
        };
        out.push_str(&format!("\r\x1b[2K{line}\r\n"));
    }
    let help = format!("↑↓ move {} ⏎ select {} esc cancel", st.sep(), st.sep());
    let help = if st.ascii {
        "up/down move - enter select - esc cancel".to_owned()
    } else {
        help
    };
    out.push_str(&format!("\r\x1b[2K {}\r\n", st.dim(&help)));
    let _ = e.write_all(out.as_bytes());
    let _ = e.flush();
}

/// Le menu en mode brut ; le terminal est toujours rétabli en sortant.
fn menu(items: &[String], default: usize, st: crate::ui::Style) -> Pick {
    use crossterm::event::{read, Event, KeyCode, KeyEventKind, KeyModifiers};
    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    if enable_raw_mode().is_err() {
        return Pick::Unsupported;
    }
    let mut sel = default.min(items.len() - 1);
    draw_menu(items, sel, st, false);
    let result = loop {
        let k = match read() {
            Ok(Event::Key(k)) => k,
            Ok(_) => continue,
            Err(_) => break Pick::Cancelled,
        };
        if k.kind == KeyEventKind::Release {
            continue;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => sel = (sel + items.len() - 1) % items.len(),
            KeyCode::Down | KeyCode::Char('j') => sel = (sel + 1) % items.len(),
            KeyCode::Home => sel = 0,
            KeyCode::End => sel = items.len() - 1,
            KeyCode::Char(c) if c.is_ascii_digit() && !ctrl => {
                let n = c.to_digit(10).unwrap_or(0) as usize;
                if (1..=items.len()).contains(&n) {
                    sel = n - 1;
                }
            }
            KeyCode::Enter => break Pick::Chosen(sel),
            KeyCode::Esc => break Pick::Cancelled,
            KeyCode::Char('c' | 'd') if ctrl => break Pick::Cancelled,
            _ => continue,
        }
        draw_menu(items, sel, st, true);
    };
    let _ = disable_raw_mode();
    // Efface le menu : l'appelant écrit lui-même la ligne de résultat.
    let mut e = std::io::stderr().lock();
    let _ = e.write_all(format!("\x1b[{}A\r\x1b[J", items.len() + 1).as_bytes());
    let _ = e.flush();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn tab_completes_commands_never_a_message() {
        let w: Vec<String> = ["/help", "/history", "/model fast"]
            .map(String::from)
            .to_vec();
        assert_eq!(completions(&w, "/h"), ["/help", "/history"]);
        assert_eq!(completions(&w, "/model f"), ["/model fast"]);
        assert_eq!(completions(&w, "/").len(), 3);
        assert!(completions(&w, "").is_empty());
        assert!(completions(&w, "help").is_empty());
    }

    #[test]
    fn typed_lines_come_back_in_the_next_session() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("cli_history");
        assert!(load_history(&p).is_empty());
        for l in ["un", "deux\nlignes C:\\new", "/model"] {
            write_history(&p, &format!("{}\n", escape(l)), true).unwrap();
        }
        assert_eq!(load_history(&p), ["un", "deux\nlignes C:\\new", "/model"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // Borné : le fichier trop long est raccourci à ses dernières lignes.
        let many: String = (0..2 * HISTORY_LINES + 5)
            .map(|i| format!("l{i}\n"))
            .collect();
        write_history(&p, &many, false).unwrap();
        let got = load_history(&p);
        assert_eq!(got.len(), HISTORY_LINES);
        assert_eq!(got.last().unwrap(), &format!("l{}", 2 * HISTORY_LINES + 4));
        let left = std::fs::read_to_string(&p).unwrap().lines().count();
        assert_eq!(left, HISTORY_LINES);
    }

    #[test]
    fn a_hidden_line_is_edited_and_cancelled_like_any_other() {
        let run = |keys: &[(KeyCode, KeyModifiers)]| {
            let mut it = keys
                .iter()
                .map(|(c, m)| Event::Key(KeyEvent::new(*c, *m)))
                .collect::<Vec<_>>()
                .into_iter();
            secret_keys(move || it.next())
        };
        let (n, c) = (KeyModifiers::NONE, KeyModifiers::CONTROL);
        let k = KeyCode::Char;
        assert_eq!(
            run(&[
                (k('a'), n),
                (k('x'), n),
                (KeyCode::Backspace, n),
                (k('B'), KeyModifiers::SHIFT),
                (KeyCode::Enter, n)
            ]),
            Input::Line("aB".into())
        );
        assert_eq!(run(&[(k('a'), n), (k('c'), c)]), Input::Interrupted);
        assert_eq!(run(&[(k('d'), c)]), Input::Eof);
        assert_eq!(run(&[(k('a'), n)]), Input::Eof);
    }
}
