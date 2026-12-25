//! `/effort`: the effort selector of the terminal, a panel of LEDs lit up to the chosen level, livelier
//! with it, and the switch of the fan-out mode under it. Without colours (`NO_COLOR`, `TERM=dumb`) or in
//! ASCII the panel is a plain gauge and nothing moves.

use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use neo_core::fan_out::NAME;

use crate::fx;
use crate::ui::Style;

/// Between two images: smooth enough, and light on a remote terminal.
const FRAME: Duration = Duration::from_millis(80);
/// The panel stops moving when nobody touches it, not to fill a remote connection for nothing.
const IDLE: Duration = Duration::from_secs(45);
/// How long the shower that greets the fan-out mode lasts, in seconds.
pub const SHOWER: f32 = 1.5;
const ROWS: usize = 2;
const MAX_WIDTH: usize = 60;

/// What the person can set.
#[derive(Debug, Clone, PartialEq)]
pub struct Dial {
    /// The levels of the model, lowest first; never empty.
    pub levels: Vec<String>,
    /// The chosen level; `None`: automatic.
    pub level: Option<usize>,
    /// The level sent when nobody chooses.
    pub auto: Option<usize>,
    /// The fan-out mode; `None`: not offered here.
    pub fan: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Dialed {
    Set(Dial),
    Cancelled,
    /// No interactive terminal: the caller shows the levels as text.
    Unsupported,
}

#[derive(Debug, PartialEq)]
enum Key {
    Changed,
    Done,
    Cancel,
    Nothing,
}

impl Dial {
    /// The level in force: the chosen one, else the automatic one.
    fn at(&self) -> usize {
        let last = self.levels.len().saturating_sub(1);
        self.level.or(self.auto).unwrap_or(0).min(last)
    }

    fn power(&self) -> f32 {
        match self.levels.len() {
            0 | 1 => 0.5,
            n => self.at() as f32 / (n - 1) as f32,
        }
    }

    fn key(&mut self, k: KeyEvent) -> Key {
        let last = self.levels.len().saturating_sub(1);
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            return match k.code {
                KeyCode::Char('c' | 'd') => Key::Cancel,
                _ => Key::Nothing,
            };
        }
        match k.code {
            KeyCode::Left | KeyCode::Down | KeyCode::Char('h') => {
                self.level = Some(self.at().saturating_sub(1));
            }
            KeyCode::Right | KeyCode::Up | KeyCode::Char('l') => {
                self.level = Some((self.at() + 1).min(last));
            }
            KeyCode::Home => self.level = Some(0),
            KeyCode::End => self.level = Some(last),
            KeyCode::Char('a') => self.level = None,
            KeyCode::Char('m') => match &mut self.fan {
                Some(on) => *on = !*on,
                None => return Key::Nothing,
            },
            KeyCode::Char(c) if c.is_ascii_digit() => match c.to_digit(10) {
                Some(n @ 1..) if n as usize <= self.levels.len() => {
                    self.level = Some(n as usize - 1);
                }
                _ => return Key::Nothing,
            },
            KeyCode::Enter => return Key::Done,
            KeyCode::Esc | KeyCode::Char('q') => return Key::Cancel,
            _ => return Key::Nothing,
        }
        Key::Changed
    }

    /// How fast the panel moves. The two highest levels clearly race, on every model that has them.
    fn speed(&self) -> f32 {
        let race = match self.levels.get(self.at()).map(String::as_str) {
            Some("xhigh") => 1.6,
            Some("max") => 2.6,
            _ => 1.0,
        };
        (0.35 + self.power() * 1.1) * race
    }

    /// The panel at a time of its scene. `shower`: how far the shower of the fan-out mode is (0 to 1).
    fn lines(&self, st: Style, columns: usize, t: f32, shower: Option<f32>) -> Vec<String> {
        let width = columns.saturating_sub(4).clamp(10, MAX_WIDTH);
        let n = self.levels.len().max(1);
        let at = self.at();
        let fill = width * (at + 1) / n;
        let mut out = vec![format!(
            "  {}  {}",
            st.dim("Effort"),
            match (self.level, self.levels.get(at)) {
                (Some(_), Some(l)) => st.accent(l),
                (None, Some(l)) if self.auto.is_some() && columns >= 48 => format!(
                    "{} {}",
                    st.accent("auto"),
                    st.dim(&format!("({l} for this model)"))
                ),
                _ => st.accent("auto"),
            }
        )];
        if still(st) {
            let bar = format!("[{}{}]", "#".repeat(fill), "-".repeat(width - fill));
            out.push(format!(" {bar}"));
        } else {
            let scene = match shower {
                Some(s) => fx::rain(st, width, ROWS, 3.0 + s * SHOWER, s),
                None => fx::pixels(st, width, ROWS, fill, t, self.power()),
            };
            out.extend(scene.into_iter().map(|l| format!("  {l}")));
        }
        out.push(format!("  {}", self.scale(st, width)));
        if let Some(on) = self.fan {
            let state = if on {
                st.green("on: the work can be split between several agents")
            } else {
                st.dim("off")
            };
            out.push(format!("  {} {state}", st.bold(&format!("{NAME} mode"))));
        }
        let sep = st.sep();
        let arrows = if st.ascii { "left/right" } else { "←→" };
        let matrix = match self.fan {
            Some(_) => format!(" {sep} m {}", NAME.to_lowercase()),
            None => String::new(),
        };
        let enter = if st.ascii { "enter" } else { "⏎" };
        let help =
            format!("{arrows} level {sep} a auto{matrix} {sep} {enter} select {sep} esc cancel");
        out.push(format!(
            "  {}",
            st.dim(
                &help
                    .chars()
                    .take(columns.saturating_sub(3))
                    .collect::<String>()
            )
        ));
        out
    }

    /// The names of the levels, each under its share of the panel.
    fn scale(&self, st: Style, width: usize) -> String {
        let n = self.levels.len().max(1);
        let room = width / n;
        let mut out = String::new();
        for (i, l) in self.levels.iter().enumerate() {
            let cell = width * (i + 1) / n - width * i / n;
            // Too narrow for the name: its first letters, a space kept between two.
            let name = l
                .chars()
                .take(room.saturating_sub(1).max(1))
                .collect::<String>();
            let pad = " ".repeat(cell.saturating_sub(name.chars().count()));
            out.push_str(&if i == self.at() {
                st.bold(&name)
            } else {
                st.dim(&name)
            });
            out.push_str(&pad);
        }
        out.trim_end().to_owned()
    }
}

/// Nothing moves in this terminal.
fn still(st: Style) -> bool {
    !st.color || st.ascii
}

pub(crate) fn columns() -> usize {
    crossterm::terminal::size().map_or(80, |(w, _)| usize::from(w))
}

fn write(text: &str) {
    use std::io::Write;
    let mut e = std::io::stderr().lock();
    let _ = e.write_all(text.as_bytes());
    let _ = e.flush();
}

/// Draws `lines` over the `drawn` ones of the image before, in one block.
pub(crate) fn draw(lines: &[String], drawn: usize) {
    let up = match drawn {
        0 => String::new(),
        n => format!("\x1b[{n}A"),
    };
    let body: String = lines.iter().map(|l| format!("\r\x1b[2K{l}\r\n")).collect();
    write(&format!("\x1b[?2026h\x1b[?25l{up}{body}\x1b[J\x1b[?2026l"));
}

pub(crate) fn erase(drawn: usize) {
    let up = match drawn {
        0 => String::new(),
        n => format!("\x1b[{n}A"),
    };
    write(&format!("{up}\r\x1b[J\x1b[?25h"));
}

/// The next key, or `None` when `wait` passes first (`None`: no limit). An error ends the wait for good.
pub(crate) fn next_key(wait: Option<Duration>) -> std::io::Result<Option<KeyEvent>> {
    let until = wait.map(|w| Instant::now() + w);
    loop {
        if let Some(end) = until {
            if !crossterm::event::poll(end.saturating_duration_since(Instant::now()))? {
                return Ok(None);
            }
        }
        match crossterm::event::read()? {
            Event::Key(k) if k.kind != KeyEventKind::Release => return Ok(Some(k)),
            Event::Resize(..) => return Ok(None),
            _ => {}
        }
    }
}

/// The selector, in raw mode; the terminal is always put back as it was.
pub fn run(mut dial: Dial, st: Style) -> Dialed {
    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    if dial.levels.is_empty() || enable_raw_mode().is_err() {
        return Dialed::Unsupported;
    }
    let (mut t, mut drawn, mut shower) = (0.0_f32, 0, None::<f32>);
    let mut touched = Instant::now();
    let mut last = Instant::now();
    let end = loop {
        let lines = dial.lines(st, columns(), t, shower);
        draw(&lines, drawn);
        drawn = lines.len();
        let asleep = still(st) || touched.elapsed() > IDLE;
        let key = next_key((!asleep).then_some(FRAME));
        let dt = last.elapsed().as_secs_f32().min(0.25);
        last = Instant::now();
        t += dt * dial.speed();
        shower = shower.map(|s| s + dt / SHOWER).filter(|s| *s < 1.0);
        let key = match key {
            Ok(Some(k)) => k,
            Ok(None) => continue,
            Err(_) => break Dialed::Cancelled,
        };
        touched = Instant::now();
        let before = dial.fan;
        match dial.key(key) {
            Key::Done => break Dialed::Set(dial),
            Key::Cancel => break Dialed::Cancelled,
            Key::Changed if dial.fan != before => shower = dial.fan.unwrap_or(false).then_some(0.0),
            Key::Changed => shower = None,
            Key::Nothing => {}
        }
    };
    erase(drawn);
    let _ = disable_raw_mode();
    end
}

/// One shower, then nothing left on screen; any key cuts it short.
pub fn shower(st: Style) {
    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    if still(st) || enable_raw_mode().is_err() {
        return;
    }
    let start = Instant::now();
    let mut drawn = 0;
    loop {
        let s = start.elapsed().as_secs_f32() / SHOWER;
        if s >= 1.0 {
            break;
        }
        let width = columns().saturating_sub(4).clamp(10, MAX_WIDTH);
        let lines: Vec<String> = fx::rain(st, width, ROWS, 3.0 + s * SHOWER, s)
            .into_iter()
            .map(|l| format!("  {l}"))
            .collect();
        draw(&lines, drawn);
        drawn = lines.len();
        if !matches!(next_key(Some(FRAME)), Ok(None)) {
            break;
        }
    }
    erase(drawn);
    let _ = disable_raw_mode();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{visible_len, Depth};

    fn dial() -> Dial {
        Dial {
            levels: ["low", "medium", "high", "xhigh"]
                .map(String::from)
                .to_vec(),
            level: None,
            auto: Some(1),
            fan: Some(false),
        }
    }
    fn press(d: &mut Dial, c: KeyCode) -> Key {
        d.key(KeyEvent::new(c, KeyModifiers::NONE))
    }

    #[test]
    fn the_arrows_start_from_the_level_in_force() {
        let mut d = dial();
        assert_eq!(press(&mut d, KeyCode::Right), Key::Changed);
        assert_eq!(d.level, Some(2));
        press(&mut d, KeyCode::End);
        press(&mut d, KeyCode::Right);
        assert_eq!(d.level, Some(3));
        press(&mut d, KeyCode::Char('1'));
        press(&mut d, KeyCode::Left);
        assert_eq!(d.level, Some(0));
        press(&mut d, KeyCode::Char('a'));
        assert_eq!(d.level, None);
        assert_eq!(press(&mut d, KeyCode::Char('9')), Key::Nothing);
        press(&mut d, KeyCode::Char('m'));
        assert_eq!(d.fan, Some(true));
        assert_eq!(press(&mut d, KeyCode::Enter), Key::Done);
        assert_eq!(press(&mut d, KeyCode::Esc), Key::Cancel);
        d.fan = None;
        assert_eq!(press(&mut d, KeyCode::Char('m')), Key::Nothing);
    }

    #[test]
    fn the_panel_fits_the_terminal_and_says_the_level() {
        let st = Style::fixed(true);
        for columns in [24, 40, 80, 200] {
            for shower in [None, Some(0.4)] {
                for l in dial().lines(st, columns, 2.0, shower).iter().take(ROWS + 2) {
                    assert!(visible_len(l) <= columns.max(30), "{columns}: {l:?}");
                }
            }
        }
        let text = dial().lines(st, 80, 0.0, None).join("\n");
        assert!(text.contains("(medium for this model)"), "{text}");
    }

    #[test]
    fn without_colours_it_is_a_plain_gauge() {
        let st = Style {
            color: false,
            depth: Depth::Ansi16,
            ascii: true,
        };
        let mut d = dial();
        d.level = Some(3);
        let l = d.lines(st, 24, 9.0, None);
        assert_eq!(l[0], "  Effort  xhigh");
        assert_eq!(l[1], " [####################]");
        assert!(l.iter().all(|l| l.is_ascii()), "{l:?}");
    }
}
