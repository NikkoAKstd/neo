//! An X11 screen: pictures by `GetImage`, mouse and keys by the XTEST extension.

use std::collections::VecDeque;
use std::path::Path;
use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::errors::{ConnectionError, ReplyError};
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    AtomEnum, ButtonIndex, ClientMessageEvent, ConnectionExt as _, EventMask, ImageFormat,
    KeyButMask, MapState, Rectangle, WindowClass, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT,
    KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::{DefaultStream, RustConnection};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::CURRENT_TIME;

use crate::{Button, Combo, Frame, Key, Modifier, Point, Screen, Window};

x11rb::atom_manager! {
    /// The names this crate uses.
    pub(crate) Atoms: AtomsCookie {
        UTF8_STRING,
        WM_STATE,
        WM_PROTOCOLS,
        WM_DELETE_WINDOW,
        WM_TAKE_FOCUS,
        _NET_ACTIVE_WINDOW,
        _NET_CLIENT_LIST,
        _NET_CLIENT_LIST_STACKING,
        _NET_CLOSE_WINDOW,
        _NET_SUPPORTED,
        _NET_SUPPORTING_WM_CHECK,
        _NET_WM_NAME,
        _NET_WM_STATE,
        _NET_WM_STATE_FULLSCREEN,
        _NET_WM_STATE_MAXIMIZED_HORZ,
        _NET_WM_STATE_MAXIMIZED_VERT,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DIALOG,
        _NET_WM_WINDOW_TYPE_NORMAL,
        _NET_WM_WINDOW_TYPE_SPLASH,
        _NET_WM_WINDOW_TYPE_UTILITY,
        _NET_WORKAREA,
    }
}

/// A text property: UTF-8, UTF-8 between the marks of a compound text (`ESC % G` … `ESC % @`), or Latin-1.
fn readable(raw: &[u8]) -> String {
    match std::str::from_utf8(raw) {
        Ok(s) => s.replace("\u{1b}%G", "").replace("\u{1b}%@", ""),
        Err(_) => raw.iter().map(|&b| char::from(b)).collect(),
    }
}

/// How an isolated display is reached: its socket and its cookie (`MIT-MAGIC-COOKIE-1`).
pub struct Access<'a> {
    pub socket: &'a Path,
    pub cookie: &'a [u8],
}

pub(crate) fn connect(access: Option<&Access<'_>>) -> Result<(RustConnection, usize), String> {
    let failed = |e: &dyn std::fmt::Display| format!("cannot open the X11 display: {e}");
    match access {
        None => RustConnection::connect(None).map_err(|e| failed(&e)),
        Some(a) => {
            let s = std::os::unix::net::UnixStream::connect(a.socket).map_err(|e| failed(&e))?;
            let (s, _) = DefaultStream::from_unix_stream(s).map_err(|e| failed(&e))?;
            RustConnection::connect_to_stream_with_auth_info(
                s,
                0,
                b"MIT-MAGIC-COOKIE-1".to_vec(),
                a.cookie.to_vec(),
            )
            .map(|c| (c, 0))
            .map_err(|e| failed(&e))
        }
    }
}

fn lost(e: impl std::fmt::Display) -> String {
    format!("the X11 display does not answer: {e}")
}

const SHIFT_L: u32 = 0xffe1;
/// Keys of the layout that mean nothing, borrowed for the characters it lacks.
const SPARES: usize = 8;

pub struct X11 {
    conn: RustConnection,
    root: u32,
    atoms: Atoms,
    first_key: u8,
    per_key: usize,
    /// The keysyms of each key, from `first_key`.
    keysyms: Vec<u32>,
    /// Unused keys, the next to borrow first, with the keysym each holds now.
    spares: VecDeque<(u8, u32)>,
}

fn keysym_of(c: char) -> u32 {
    match c {
        '\u{20}'..='\u{7e}' | '\u{a0}'..='\u{ff}' => c as u32,
        c => 0x0100_0000 | c as u32,
    }
}

fn keysym(k: Key) -> u32 {
    match k {
        Key::Char(c) => keysym_of(c),
        Key::Space => 0x20,
        Key::Enter => 0xff0d,
        Key::Tab => 0xff09,
        Key::Escape => 0xff1b,
        Key::Backspace => 0xff08,
        Key::Delete => 0xffff,
        Key::Insert => 0xff63,
        Key::Left => 0xff51,
        Key::Up => 0xff52,
        Key::Right => 0xff53,
        Key::Down => 0xff54,
        Key::PageUp => 0xff55,
        Key::PageDown => 0xff56,
        Key::Home => 0xff50,
        Key::End => 0xff57,
        Key::F(n) => 0xffbd + u32::from(n),
    }
}

impl X11 {
    /// The display of the session (`$DISPLAY`), or an isolated one.
    pub fn open(access: Option<&Access<'_>>) -> Result<X11, String> {
        let (conn, screen) = connect(access)?;
        let setup = conn.setup();
        let root = setup.roots[screen].root;
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let has = conn
            .xtest_get_version(2, 2)
            .map_err(lost)?
            .reply()
            .map_err(|_| "this X11 display has no XTEST extension".to_string())?;
        let _ = has;
        let atoms = Atoms::new(&conn).map_err(lost)?.reply().map_err(lost)?;
        let map = conn
            .get_keyboard_mapping(min, max - min + 1)
            .map_err(lost)?
            .reply()
            .map_err(lost)?;
        let per_key = usize::from(map.keysyms_per_keycode).max(1);
        let spares = map
            .keysyms
            .chunks(per_key)
            .enumerate()
            .filter(|(_, syms)| syms.iter().all(|s| *s == 0))
            .map(|(i, _)| (min + i as u8, 0))
            .rev()
            .take(SPARES)
            .collect();
        Ok(X11 {
            root,
            atoms,
            first_key: min,
            per_key,
            keysyms: map.keysyms,
            spares,
            conn,
        })
    }

    fn sync(&self) -> Result<(), String> {
        self.conn.sync().map_err(lost)
    }

    fn fake(&self, kind: u8, detail: u8) -> Result<(), String> {
        self.conn
            .xtest_fake_input(kind, detail, CURRENT_TIME, self.root, 0, 0, 0)
            .map_err(lost)?;
        Ok(())
    }

    /// The key that gives `sym`, and whether Shift is needed.
    fn find(&self, sym: u32) -> Option<(u8, bool)> {
        [false, true].into_iter().find_map(|shift| {
            let at = usize::from(shift);
            let i = self
                .keysyms
                .chunks(self.per_key)
                .position(|k| k.get(at) == Some(&sym))?;
            Some((self.first_key + i as u8, shift))
        })
    }

    /// Same, with a borrowed key when the layout has none.
    fn find_or_borrow(&mut self, sym: u32) -> Result<(u8, bool), String> {
        if let Some(k) = self.find(sym) {
            return Ok(k);
        }
        if let Some((k, _)) = self.spares.iter().find(|(_, s)| *s == sym) {
            return Ok((*k, false));
        }
        let (key, before) = self
            .spares
            .pop_front()
            .ok_or("the keyboard layout has no room for this character")?;
        if before != 0 {
            // The programs must have read what it gave before it changes.
            std::thread::sleep(Duration::from_millis(120));
        }
        self.assign(key, sym)?;
        self.spares.push_back((key, sym));
        // Time for the programs to learn the new key.
        std::thread::sleep(Duration::from_millis(40));
        Ok((key, false))
    }

    fn assign(&self, key: u8, sym: u32) -> Result<(), String> {
        self.conn
            .change_keyboard_mapping(1, key, self.per_key as u8, &vec![sym; self.per_key])
            .map_err(lost)?;
        self.sync()
    }

    fn tap(&self, key: u8, held: &[u8]) -> Result<(), String> {
        for h in held {
            self.fake(KEY_PRESS_EVENT, *h)?;
        }
        self.fake(KEY_PRESS_EVENT, key)?;
        self.fake(KEY_RELEASE_EVENT, key)?;
        for h in held.iter().rev() {
            self.fake(KEY_RELEASE_EVENT, *h)?;
        }
        self.sync()
    }

    fn text_property(&self, w: u32, atom: u32) -> Option<String> {
        let r = self
            .conn
            .get_property(false, w, atom, AtomEnum::ANY, 0, 256)
            .ok()?
            .reply()
            .ok()?;
        (r.format == 8 && !r.value.is_empty()).then(|| readable(&r.value))
    }

    fn window_property(&self, w: u32, atom: u32) -> Option<u32> {
        let r = self
            .conn
            .get_property(false, w, atom, AtomEnum::ANY, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        let v = r.value32()?.next();
        v.filter(|w| *w != 0)
    }

    /// The program of a window: the class (`("soffice", "libreoffice-calc")`: the second).
    fn class(&self, w: u32) -> Option<String> {
        let raw = self.text_property(w, AtomEnum::WM_CLASS.into())?;
        raw.split('\0').rfind(|s| !s.is_empty()).map(str::to_owned)
    }

    fn title(&self, w: u32) -> String {
        self.text_property(w, self.atoms._NET_WM_NAME)
            .or_else(|| self.text_property(w, AtomEnum::WM_NAME.into()))
            .unwrap_or_default()
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect()
    }

    /// The program's window inside a frame drawn by the window manager.
    fn client_of(&self, w: u32, depth: u8) -> Option<(u32, String)> {
        if let Some(c) = self.class(w) {
            return Some((w, c));
        }
        if depth == 0 {
            return None;
        }
        let kids = self.conn.query_tree(w).ok()?.reply().ok()?.children;
        kids.into_iter()
            .take(16)
            .find_map(|k| self.client_of(k, depth - 1))
    }

    /// `w` as it is on the screen; `None`: gone, hidden, or it shows nothing.
    /// The part of `whole` (left, top, right, bottom) where `w` gets the clicks; `None`: nowhere.
    fn touched(&self, w: u32, whole: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
        let Some(r) = self
            .conn
            .shape_get_rectangles(w, shape::SK::INPUT)
            .ok()
            .and_then(|c| c.reply().ok())
        else {
            return Some(whole);
        };
        let of = |r: &Rectangle| {
            let (x, y) = (i32::from(r.x), i32::from(r.y));
            (x, y, x + i32::from(r.width), y + i32::from(r.height))
        };
        let all = r
            .rectangles
            .iter()
            .map(of)
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))?;
        let part = (
            all.0.max(whole.0),
            all.1.max(whole.1),
            all.2.min(whole.2),
            all.3.min(whole.3),
        );
        (part.0 < part.2 && part.1 < part.3).then_some(part)
    }

    fn describe(&self, w: u32) -> Option<Window> {
        let a = self.conn.get_window_attributes(w).ok()?.reply().ok()?;
        if a.map_state != MapState::VIEWABLE || a.class == WindowClass::INPUT_ONLY {
            return None;
        }
        let g = self.conn.get_geometry(w).ok()?.reply().ok()?;
        let o = self
            .conn
            .translate_coordinates(w, self.root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        let (id, app) = self.client_of(w, 3).unwrap_or((w, String::new()));
        let mut place = (0, 0, i32::from(g.width), i32::from(g.height));
        if a.override_redirect {
            // The clicks go through what a compositor lays over the whole screen, or through a part of it.
            place = self.touched(w, place)?;
        }
        Some(Window {
            id: u64::from(id),
            app,
            title: self.title(id),
            x: i32::from(o.dst_x) + place.0,
            y: i32::from(o.dst_y) + place.1,
            w: (place.2 - place.0) as u32,
            h: (place.3 - place.1) as u32,
        })
    }

    fn tell_root(&self, w: u32, kind: u32, data: [u32; 5]) -> Result<(), String> {
        let ev = ClientMessageEvent::new(32, w, kind, data);
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        self.conn
            .send_event(false, self.root, mask, ev)
            .map_err(lost)?;
        self.sync()
    }

    /// Asks a window to close, as its cross does.
    pub fn close(&self, id: u64) -> Result<(), String> {
        let w = u32::try_from(id).map_err(|_| "no such window")?;
        self.tell_root(w, self.atoms._NET_CLOSE_WINDOW, [CURRENT_TIME, 2, 0, 0, 0])
    }
}

impl Drop for X11 {
    fn drop(&mut self) {
        let used: Vec<u8> = self
            .spares
            .iter()
            .filter_map(|(k, s)| (*s != 0).then_some(*k))
            .collect();
        if !used.is_empty() {
            std::thread::sleep(Duration::from_millis(120));
            for k in used {
                let _ = self.assign(k, 0);
            }
        }
    }
}

impl Screen for X11 {
    fn size(&mut self) -> Result<(u32, u32), String> {
        let g = self
            .conn
            .get_geometry(self.root)
            .map_err(lost)?
            .reply()
            .map_err(lost)?;
        Ok((u32::from(g.width), u32::from(g.height)))
    }

    fn capture(&mut self) -> Result<Frame, String> {
        let (w, h) = self.size()?;
        let img = self
            .conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                self.root,
                0,
                0,
                w as u16,
                h as u16,
                u32::MAX,
            )
            .map_err(lost)?
            .reply()
            .map_err(lost)?;
        let setup = self.conn.setup();
        let four = setup
            .pixmap_formats
            .iter()
            .any(|f| f.depth == img.depth && f.bits_per_pixel == 32);
        let little = setup.image_byte_order == x11rb::protocol::xproto::ImageOrder::LSB_FIRST;
        if !four || !little || img.data.len() != (w * h * 4) as usize {
            return Err("this X11 display has a pixel format that is not supported".into());
        }
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for p in img.data.chunks_exact(4) {
            rgb.extend_from_slice(&[p[2], p[1], p[0]]);
        }
        Ok(Frame {
            width: w,
            height: h,
            rgb,
        })
    }

    fn pointer(&mut self) -> Result<Point, String> {
        let p = self
            .conn
            .query_pointer(self.root)
            .map_err(lost)?
            .reply()
            .map_err(lost)?;
        Ok(Point {
            x: i32::from(p.root_x),
            y: i32::from(p.root_y),
        })
    }

    fn move_to(&mut self, p: Point) -> Result<(), String> {
        let at = |v: i32| v.clamp(0, i32::from(i16::MAX)) as i16;
        self.conn
            .xtest_fake_input(
                MOTION_NOTIFY_EVENT,
                0,
                CURRENT_TIME,
                self.root,
                at(p.x),
                at(p.y),
                0,
            )
            .map_err(lost)?;
        self.sync()
    }

    fn button(&mut self, b: Button, down: bool, _count: u32) -> Result<(), String> {
        let detail = match b {
            Button::Left => ButtonIndex::M1,
            Button::Middle => ButtonIndex::M2,
            Button::Right => ButtonIndex::M3,
        };
        let kind = if down {
            BUTTON_PRESS_EVENT
        } else {
            BUTTON_RELEASE_EVENT
        };
        self.fake(kind, detail.into())?;
        self.sync()
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<(), String> {
        for (n, less, more) in [(dy, 4, 5), (dx, 6, 7)] {
            let wheel = if n < 0 { less } else { more };
            for _ in 0..n.unsigned_abs() {
                self.fake(BUTTON_PRESS_EVENT, wheel)?;
                self.fake(BUTTON_RELEASE_EVENT, wheel)?;
                self.sync()?;
                std::thread::sleep(Duration::from_millis(12));
            }
        }
        Ok(())
    }

    fn press(&mut self, combo: &Combo) -> Result<(), String> {
        let mut held = Vec::new();
        for m in &combo.modifiers {
            let sym = match m {
                Modifier::Ctrl => 0xffe3,
                Modifier::Shift => SHIFT_L,
                Modifier::Alt => 0xffe9,
                Modifier::Meta => 0xffeb,
            };
            held.push(self.find_or_borrow(sym)?.0);
        }
        // `ctrl+S` is Control and the S key, not Shift.
        let key = match combo.key {
            Key::Char(c) if !combo.modifiers.is_empty() => {
                Key::Char(c.to_lowercase().next().unwrap_or(c))
            }
            k => k,
        };
        let (code, shift) = self.find_or_borrow(keysym(key))?;
        if shift && !combo.modifiers.contains(&Modifier::Shift) {
            held.push(self.find_or_borrow(SHIFT_L)?.0);
        }
        self.tap(code, &held)
    }

    fn text(&mut self, text: &str) -> Result<(), String> {
        let shift_key = self.find_or_borrow(SHIFT_L)?.0;
        let caps = self
            .conn
            .query_pointer(self.root)
            .map_err(lost)?
            .reply()
            .is_ok_and(|p| p.mask.contains(KeyButMask::LOCK));
        for c in text.chars() {
            let sym = match c {
                '\n' => keysym(Key::Enter),
                '\t' => keysym(Key::Tab),
                c if c.is_control() => continue,
                c => keysym_of(c),
            };
            let (code, shift) = self.find_or_borrow(sym)?;
            let shift = shift != (caps && c.is_alphabetic() && self.find(sym).is_some());
            self.tap(
                code,
                if shift {
                    std::slice::from_ref(&shift_key)
                } else {
                    &[]
                },
            )?;
            std::thread::sleep(Duration::from_millis(6));
        }
        Ok(())
    }

    fn windows(&mut self) -> Result<Vec<Window>, String> {
        let kids = self
            .conn
            .query_tree(self.root)
            .map_err(lost)?
            .reply()
            .map_err(lost)?
            .children;
        // The tree goes from the bottom to the top.
        Ok(kids
            .into_iter()
            .rev()
            .filter_map(|w| self.describe(w))
            .collect())
    }

    fn focused(&mut self) -> Result<Option<Window>, String> {
        let active = self.window_property(self.root, self.atoms._NET_ACTIVE_WINDOW);
        let w = match active {
            Some(w) => w,
            None => {
                let f = self
                    .conn
                    .get_input_focus()
                    .map_err(lost)?
                    .reply()
                    .map_err(lost)?
                    .focus;
                if f <= 1 {
                    return Ok(None);
                }
                f
            }
        };
        Ok(self.describe(w))
    }

    fn focus(&mut self, id: u64) -> Result<(), String> {
        let w = u32::try_from(id).map_err(|_| "no such window")?;
        self.tell_root(w, self.atoms._NET_ACTIVE_WINDOW, [2, CURRENT_TIME, 0, 0, 0])
    }
}

/// Errors that only mean a window is gone.
pub(crate) fn ignore_gone(r: Result<(), ReplyError>) -> Result<(), ConnectionError> {
    match r {
        Err(ReplyError::ConnectionError(e)) => Err(e),
        _ => Ok(()),
    }
}

/// The content of an `XAUTHORITY` file that gives `cookie` for every display.
pub fn xauthority(cookie: &[u8]) -> Vec<u8> {
    const WILD: u16 = 0xffff;
    let mut out = WILD.to_be_bytes().to_vec();
    let name: &[u8] = b"MIT-MAGIC-COOKIE-1";
    for field in [&b""[..], b"", name, cookie] {
        out.extend_from_slice(&(field.len() as u16).to_be_bytes());
        out.extend_from_slice(field);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::readable;

    #[test]
    fn titles_are_read_in_the_encodings_programs_use() {
        assert_eq!(readable("été — a".as_bytes()), "été — a");
        assert_eq!(
            readable("ventes.csv \u{1b}%G—\u{1b}%@ Calc".as_bytes()),
            "ventes.csv — Calc"
        );
        assert_eq!(readable(b"\xe9t\xe9"), "été");
    }
}
