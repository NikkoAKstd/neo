//! The keys a model names: `ctrl+s`, `alt+Tab`, `Enter`, `cmd+shift+4`.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Modifier {
    Ctrl,
    Shift,
    Alt,
    /// Command on macOS, Super elsewhere.
    Meta,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Insert,
    Space,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    /// `F1` to `F12`.
    F(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combo {
    pub modifiers: Vec<Modifier>,
    pub key: Key,
}

fn modifier(name: &str) -> Option<Modifier> {
    Some(match name {
        "ctrl" | "control" => Modifier::Ctrl,
        "shift" => Modifier::Shift,
        "alt" | "option" | "opt" => Modifier::Alt,
        "cmd" | "command" | "meta" | "super" | "win" => Modifier::Meta,
        _ => return None,
    })
}

fn key(name: &str) -> Option<Key> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return (!c.is_control()).then_some(if c == ' ' { Key::Space } else { Key::Char(c) });
    }
    let lower = name.to_ascii_lowercase();
    if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        return (1..=12).contains(&n).then_some(Key::F(n));
    }
    Some(match lower.as_str() {
        "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "escape" | "esc" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "insert" => Key::Insert,
        "space" => Key::Space,
        "up" | "arrowup" => Key::Up,
        "down" | "arrowdown" => Key::Down,
        "left" | "arrowleft" => Key::Left,
        "right" | "arrowright" => Key::Right,
        "pageup" | "page_up" => Key::PageUp,
        "pagedown" | "page_down" => Key::PageDown,
        "home" => Key::Home,
        "end" => Key::End,
        "plus" => Key::Char('+'),
        "minus" => Key::Char('-'),
        _ => return None,
    })
}

impl Combo {
    /// `ctrl+s`; the key itself comes last.
    pub fn parse(s: &str) -> Result<Combo, String> {
        let unknown = || {
            format!(
                "unknown key {:?}: write it like \"Enter\", \"ctrl+s\", \"alt+Tab\", \"F5\"",
                s.chars().take(40).collect::<String>()
            )
        };
        let s = s.trim();
        // `ctrl++` ends with the plus key.
        let (mods, last) = match s.strip_suffix("++") {
            Some(m) => (m, "+"),
            None => s
                .rsplit_once('+')
                .filter(|(_, k)| !k.is_empty())
                .unwrap_or(("", s)),
        };
        let mut modifiers = Vec::new();
        for m in mods.split('+').filter(|m| !m.is_empty()) {
            let m = modifier(&m.trim().to_ascii_lowercase()).ok_or_else(unknown)?;
            if !modifiers.contains(&m) {
                modifiers.push(m);
            }
        }
        Ok(Combo {
            modifiers,
            key: key(last.trim()).ok_or_else(unknown)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_read_as_models_write_them() {
        let c = |s: &str| Combo::parse(s).unwrap();
        assert_eq!(c("Return").key, Key::Enter);
        assert_eq!(c("ctrl+S").key, Key::Char('S'));
        assert_eq!(
            c("Ctrl+Shift+t").modifiers,
            [Modifier::Ctrl, Modifier::Shift]
        );
        assert_eq!(c("cmd+space").key, Key::Space);
        assert_eq!(c("+").key, Key::Char('+'));
        assert_eq!(c("ctrl++").key, Key::Char('+'));
        assert_eq!(c("F12").key, Key::F(12));
        assert_eq!(c("f").key, Key::Char('f'));
        for bad in ["", "ctrl+", "ctrl", "F13", "hyper+a", "a+b", "enter now"] {
            assert!(Combo::parse(bad).is_err(), "{bad:?}");
        }
    }
}
