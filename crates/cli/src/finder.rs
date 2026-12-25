//! A list one narrows by typing: the repositories and the branches of `/code` are too many for a plain
//! menu. The same keys as the other menus, and the letters filter.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::dial::{columns, draw, erase, next_key};
use crate::ui::Style;
use crate::util::truncate;

/// Rows shown at once.
const SHOWN: usize = 8;
/// Widest a label gets before the notes start.
const LABEL: usize = 44;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Row {
    pub label: String,
    /// What helps to recognise it, dimmed after the label.
    pub note: String,
}

impl Row {
    pub fn new(label: impl Into<String>, note: impl Into<String>) -> Row {
        Row {
            label: label.into(),
            note: note.into(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Finder {
    pub rows: Vec<Row>,
    /// What Enter does with a text no row carries (`look up`); `None`: only the rows can be chosen.
    pub free: Option<&'static str>,
    typed: String,
    at: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Row(usize),
    Text(String),
    Cancelled,
    /// No interactive terminal: the caller asks another way (a number, a name).
    Unsupported,
}

#[derive(Debug, PartialEq)]
enum Step {
    Go,
    End(Found),
}

impl Finder {
    pub fn new(rows: Vec<Row>, at: usize, free: Option<&'static str>) -> Finder {
        Finder {
            rows,
            free,
            typed: String::new(),
            at,
        }
    }

    /// The rows that hold what was typed; `None` last: the typed text itself.
    fn shown(&self) -> Vec<Option<usize>> {
        let q = self.typed.to_lowercase();
        let has = |r: &Row| r.label.to_lowercase().contains(&q);
        let mut list: Vec<Option<usize>> = (0..self.rows.len())
            .filter(|i| has(&self.rows[*i]))
            .map(Some)
            .collect();
        let known = self.rows.iter().any(|r| r.label.to_lowercase() == q);
        if self.free.is_some() && !q.trim().is_empty() && !known {
            list.push(None);
        }
        list
    }

    fn key(&mut self, k: KeyEvent) -> Step {
        let n = self.shown().len();
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Char('c' | 'd') if ctrl => return Step::End(Found::Cancelled),
            KeyCode::Char('u') if ctrl => self.retype(String::new()),
            KeyCode::Esc => return Step::End(Found::Cancelled),
            KeyCode::Up if n > 0 => self.at = (self.at + n - 1) % n,
            KeyCode::Down | KeyCode::Tab if n > 0 => self.at = (self.at + 1) % n,
            KeyCode::PageUp => self.at = self.at.saturating_sub(SHOWN),
            KeyCode::PageDown => self.at = (self.at + SHOWN).min(n.saturating_sub(1)),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = n.saturating_sub(1),
            KeyCode::Enter => match self.shown().get(self.at) {
                Some(Some(i)) => return Step::End(Found::Row(*i)),
                Some(None) => return Step::End(Found::Text(self.typed.trim().to_owned())),
                None => {}
            },
            KeyCode::Backspace => {
                let mut t = std::mem::take(&mut self.typed);
                t.pop();
                self.retype(t);
            }
            KeyCode::Char(c) if !ctrl && !c.is_control() && self.typed.chars().count() < 200 => {
                let t = format!("{}{c}", self.typed);
                self.retype(t);
            }
            _ => {}
        }
        Step::Go
    }

    fn retype(&mut self, t: String) {
        self.typed = t;
        self.at = 0;
    }

    fn lines(&self, st: Style, width: usize) -> Vec<String> {
        let list = self.shown();
        let room = width.saturating_sub(7).max(10);
        let caret = if st.ascii { "_" } else { "▏" };
        let typed = if self.typed.is_empty() {
            format!("{}{}", st.accent(caret), st.dim("type to filter"))
        } else {
            let tail: Vec<char> = self.typed.chars().collect();
            let tail: String = tail[tail.len().saturating_sub(room)..].iter().collect();
            format!("{}{}", st.bold(&tail), st.accent(caret))
        };
        let mut out = vec![format!("  {} {typed}", st.accent(st.g_prompt()))];
        let from = self.at.saturating_sub(SHOWN - 1);
        let page: Vec<_> = list.iter().enumerate().skip(from).take(SHOWN).collect();
        let label = |i: &usize| self.rows[*i].label.chars().count();
        let pad = page.iter().filter_map(|(_, r)| r.as_ref().map(label));
        let pad = pad.filter(|n| *n <= LABEL).max().unwrap_or(0);
        for (n, row) in page {
            let on = n == self.at;
            let mark = if on {
                st.accent(st.g_on())
            } else {
                st.dim(st.g_off())
            };
            let (text, note) = match row {
                Some(i) => (self.rows[*i].label.clone(), self.rows[*i].note.clone()),
                None => (
                    format!("{} {}", self.free.unwrap_or_default(), self.typed.trim()),
                    String::new(),
                ),
            };
            let text = truncate(&text, room);
            let used = text.chars().count().max(pad);
            let gap = " ".repeat(used - text.chars().count() + 2);
            let text = if on { st.bold(&text) } else { text };
            let left = room.saturating_sub(used + 2);
            let note = if note.is_empty() || left < 8 {
                String::new()
            } else {
                format!("{gap}{}", st.dim(&truncate(&note, left)))
            };
            out.push(format!("   {mark} {text}{note}"));
        }
        if list.is_empty() {
            out.push(format!("     {}", st.dim("nothing by that name")));
        }
        let sep = st.sep();
        let keys = if st.ascii {
            format!("up/down move {sep} enter select {sep} esc back")
        } else {
            format!("↑↓ move {sep} ⏎ select {sep} esc back")
        };
        let count = if list.len() > SHOWN {
            format!(" {sep} {}/{}", self.at + 1, list.len())
        } else {
            String::new()
        };
        let help = truncate(&format!("{keys}{count}"), width.saturating_sub(3).max(10));
        out.push(format!("  {}", st.dim(&help)));
        out
    }
}

/// The list, in raw mode; it is erased at the end: the caller writes what was chosen.
pub fn run(mut f: Finder, st: Style) -> Found {
    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    if enable_raw_mode().is_err() {
        return Found::Unsupported;
    }
    let mut drawn = 0;
    let end = loop {
        let lines = f.lines(st, columns());
        draw(&lines, drawn);
        drawn = lines.len();
        match next_key(None) {
            Ok(Some(k)) => {
                if let Step::End(found) = f.key(k) {
                    break found;
                }
            }
            Ok(None) => {}
            Err(_) => break Found::Cancelled,
        }
    };
    erase(drawn);
    let _ = disable_raw_mode();
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{strip_ansi, visible_len};

    fn finder(free: Option<&'static str>) -> Finder {
        let rows = ["acme/shop", "acme/api", "acme/site"].map(|l| Row::new(l, "a note about it"));
        Finder::new(rows.to_vec(), 0, free)
    }

    fn press(f: &mut Finder, c: KeyCode) -> Step {
        f.key(KeyEvent::new(c, KeyModifiers::NONE))
    }

    fn write(f: &mut Finder, t: &str) {
        for c in t.chars() {
            assert_eq!(press(f, KeyCode::Char(c)), Step::Go);
        }
    }

    #[test]
    fn typing_narrows_the_list_and_enter_takes_the_row_itself() {
        let mut f = finder(None);
        write(&mut f, "AP");
        assert_eq!(f.shown(), [Some(1)]);
        assert_eq!(press(&mut f, KeyCode::Enter), Step::End(Found::Row(1)));
        write(&mut f, "zz");
        assert!(f.shown().is_empty());
        assert_eq!(press(&mut f, KeyCode::Enter), Step::Go, "nothing to take");
        for _ in 0..4 {
            press(&mut f, KeyCode::Backspace);
        }
        assert_eq!(press(&mut f, KeyCode::Up), Step::Go);
        assert_eq!(press(&mut f, KeyCode::Enter), Step::End(Found::Row(2)));
        assert_eq!(press(&mut f, KeyCode::Esc), Step::End(Found::Cancelled));
    }

    #[test]
    fn a_name_that_is_not_in_the_list_can_be_looked_up_when_the_caller_allows_it() {
        let mut f = finder(Some("look up"));
        write(&mut f, "other/repo");
        assert_eq!(f.shown(), [None]);
        let text = f.lines(Style::fixed(false), 80).join("\n");
        assert!(text.contains("look up other/repo"), "{text}");
        assert_eq!(
            press(&mut f, KeyCode::Enter),
            Step::End(Found::Text("other/repo".into()))
        );
        let mut f = finder(Some("look up"));
        write(&mut f, "acme/api");
        assert_eq!(f.shown(), [Some(1)], "a known name is only its row");
    }

    #[test]
    fn no_line_is_wider_than_the_terminal_and_the_selection_stays_in_sight() {
        let rows: Vec<Row> = (0..40)
            .map(|i| {
                Row::new(
                    format!("owner/{}{i}", "long".repeat(i % 14)),
                    "n".repeat(90),
                )
            })
            .collect();
        let mut f = Finder::new(rows, 0, Some("look up"));
        for _ in 0..25 {
            press(&mut f, KeyCode::Down);
            for width in [30, 60, 100] {
                let lines = f.lines(Style::fixed(true), width);
                assert!(lines.iter().all(|l| visible_len(l) <= width), "{lines:#?}");
                let on = Style::fixed(true).g_on();
                assert!(lines.iter().any(|l| strip_ansi(l).contains(on)));
            }
        }
    }
}
