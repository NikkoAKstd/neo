//! What a person's own computer lets an agent see and touch.
//!
//! The checks are made here, on that computer, right before each action: the server says which program the
//! person agreed to, and nothing is done to another one. What must stay out of reach (password managers,
//! system settings, terminals, neo's own page where the agent's requests are answered) is black in the
//! pictures and refused.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{act, settled, Action, Combo, Frame, Key, Modifier, Point, Screen, View, Window};

/// Never shown nor used, whatever the person asks: what keeps secrets, and what asks for them.
const SECRETS: [&str; 26] = [
    "1password",
    "authenticator",
    "bitwarden",
    "dashlane",
    "enpass",
    "gcr-prompter",
    "gnome-keyring",
    "keepass",
    "keychain",
    "kwallet",
    "lastpass",
    "loginwindow",
    "nordpass",
    "pass",
    "passwords",
    "mots de passe",
    "pinentry",
    "polkit",
    "proton pass",
    "protonpass",
    "securityagent",
    "seahorse",
    "coreautha",
    "localauthentication",
    "trousseau",
    "systemuiserver",
];
/// Kept away unless the person names them: they reach the whole computer.
const POWERFUL: [&str; 32] = [
    "alacritty",
    "control center",
    "centre de contrôle",
    "foot",
    "ghostty",
    "gnome-control-center",
    "gnome-terminal",
    "guake",
    "hyper",
    "iterm",
    "kitty",
    "konsole",
    "kgx",
    "org.gnome.console",
    "org.gnome.settings",
    "ptyxis",
    "réglages système",
    "préférences système",
    "rxvt",
    "script editor",
    "éditeur de script",
    "system preferences",
    "system settings",
    "systemsettings",
    "terminal",
    "terminator",
    "tilix",
    "warp",
    "wezterm",
    "xterm",
    "xfce4-settings",
    "yakuake",
];

/// A person who moves the mouse has it for this long after their last move.
const STILL: Duration = Duration::from_millis(1500);
const STILL_MAX: Duration = Duration::from_secs(20);
/// Characters typed between two looks at who gets them.
const TYPED_AT_ONCE: usize = 40;
const WINDOWS_MAX: usize = 40;
pub const WAIT_MAX: u64 = 15;

/// What the person agreed to lend.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    /// Only these programs (part of a name is enough); empty: every one that is not kept away.
    pub only: Vec<String>,
}

fn is(app: &str, names: &[&str]) -> bool {
    let app = app.to_lowercase();
    names.iter().any(|n| match *n {
        // Short words are names, not parts of one ("compass", "football", "hyperion").
        "pass" | "foot" | "hyper" | "warp" | "terminal" | "passwords" => app == *n,
        n => app.contains(n),
    })
}

/// The title of a page of neo: the cards the agent waits for are answered there.
fn is_neo(w: &Window) -> bool {
    let t = w.title.trim();
    let first = t
        .split([' ', '-', '—', '–'])
        .find(|s| !s.is_empty() && *s != "…");
    t.contains("· Neo")
        || first == Some("Neo")
        || w.app.eq_ignore_ascii_case("neo")
        || (t.starts_with('●') && t.contains(" · "))
}

impl Rules {
    /// Why this window is neither shown nor used, if it is not.
    pub fn refuses(&self, w: &Window) -> Option<&'static str> {
        let app = w.app.to_lowercase();
        let named = |n: &String| !n.trim().is_empty() && app.contains(&n.trim().to_lowercase());
        if is(&w.app, &SECRETS) {
            Some("it keeps secrets, or asks for them")
        } else if is_neo(w) {
            Some("it is neo's own page, where the person answers your requests")
        } else if !self.only.is_empty() {
            (!self.only.iter().any(named))
                .then_some("it is not among the programs the person lends")
        } else if is(&w.app, &POWERFUL) {
            Some("it reaches the whole computer (the person can lend it by its name, with --only)")
        } else {
            None
        }
    }
}

/// Shortcuts of the system rather than of the program in front.
fn of_the_system(c: &Combo, mac: bool) -> bool {
    let has = |m: Modifier| c.modifiers.contains(&m);
    let (ctrl, alt, meta, shift) = (
        has(Modifier::Ctrl),
        has(Modifier::Alt),
        has(Modifier::Meta),
        has(Modifier::Shift),
    );
    if mac {
        let with_meta = match c.key {
            Key::Space | Key::Tab => true,
            Key::Escape | Key::Char('d') => alt,
            Key::Char('q' | 'Q') => shift,
            _ => false,
        };
        let with_ctrl = matches!(
            c.key,
            Key::Up | Key::Down | Key::Left | Key::Right | Key::F(_) | Key::Space
        );
        return (meta && (ctrl || with_meta)) || (ctrl && with_ctrl);
    }
    meta || (ctrl && alt)
        || (alt && matches!(c.key, Key::Tab | Key::Escape | Key::Space | Key::F(1 | 2)))
}

/// What the server asks.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Order {
    Look,
    Wait {
        seconds: u64,
    },
    /// `app`: the program the person agreed to.
    Act {
        act: Action,
        app: String,
    },
    Focus {
        window: u64,
        app: String,
    },
}

/// A window, where it is in the picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Place {
    pub id: u64,
    pub app: String,
    pub title: String,
    pub front: bool,
    /// Why it is black, if it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<&'static str>,
    /// Left, top, right, bottom.
    pub at: [i32; 4],
}

/// What is sent after each order.
#[derive(Debug, Clone, Serialize)]
pub struct Shown {
    pub size: (u32, u32),
    pub pointer: (i32, i32),
    pub windows: Vec<Place>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip)]
    pub jpeg: Vec<u8>,
}

/// The person's screen, and the rules it is lent with.
pub struct Lent {
    screen: Box<dyn Screen>,
    rules: Rules,
    /// Set when the person, or the server, stops what is being done.
    stop: Arc<AtomicBool>,
    view: Option<View>,
    /// Where the last order left the pointer: elsewhere, the person moved it.
    left: Option<Point>,
    mac: bool,
}

fn near(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() <= 3 && (a.y - b.y).abs() <= 3
}

impl Lent {
    pub fn new(screen: Box<dyn Screen>, rules: Rules, stop: Arc<AtomicBool>) -> Lent {
        Lent {
            screen,
            rules,
            stop,
            view: None,
            left: None,
            mac: cfg!(target_os = "macos"),
        }
    }

    /// The windows, front to back, and the one that gets the keys. A menu that says no name, and the menu bar of a
    /// Mac, are of the program in front.
    fn windows(&mut self) -> Result<(Vec<Window>, Option<Window>), String> {
        let front = self.screen.focused()?;
        let mut all = self.screen.windows()?;
        let mac = self.mac;
        for w in &mut all {
            if w.app.is_empty() || (mac && w.app == "Window Server") {
                if let Some(f) = &front {
                    w.app.clone_from(&f.app);
                }
            }
        }
        Ok((all, front))
    }

    /// The windows of the screen and whether each is lent, for the person who checks.
    pub fn list(&mut self) -> Result<Vec<(Window, Option<&'static str>)>, String> {
        let (all, _) = self.windows()?;
        Ok(all
            .into_iter()
            .map(|w| {
                let r = self.rules.refuses(&w);
                (w, r)
            })
            .collect())
    }

    /// The program that would get what `action` does.
    fn target(&mut self, action: &Action) -> Result<Window, String> {
        let view = self
            .view
            .as_ref()
            .ok_or("take a screenshot first: the coordinates are those of the last one")?;
        let points = action
            .points()
            .into_iter()
            .map(|(x, y)| view.on_screen(x, y))
            .collect::<Result<Vec<_>, _>>()?;
        let (all, front) = self.windows()?;
        if points.is_empty() {
            return front.ok_or_else(|| "no window gets the keys: click in one first".into());
        }
        let mut hit: Option<Window> = None;
        for p in points {
            let w = all
                .iter()
                .find(|w| w.holds(p))
                .ok_or("there is no window at this place")?;
            if hit.as_ref().is_some_and(|h| h.app != w.app) {
                return Err("a drag stays in one program".into());
            }
            hit = Some(w.clone());
        }
        hit.ok_or_else(|| "there is no window at this place".into())
    }

    fn lent(&self, w: &Window, app: &str) -> Result<(), String> {
        if let Some(why) = self.rules.refuses(w) {
            return Err(format!("this window is not lent: {why}. Nothing was done"));
        }
        if w.app != app {
            return Err(format!(
                "the screen changed: this is now in {:?}, not in {app:?}. Nothing was done: take a screenshot",
                w.app
            ));
        }
        Ok(())
    }

    /// `true` when the person was moving the mouse: they are left alone until they stop.
    fn person_is_there(&mut self) -> Result<bool, String> {
        let mut last = self.screen.pointer()?;
        if self.left.is_none_or(|l| near(l, last)) {
            return Ok(false);
        }
        let start = Instant::now();
        let mut still = Instant::now();
        while still.elapsed() < STILL && start.elapsed() < STILL_MAX && !self.stopped() {
            std::thread::sleep(Duration::from_millis(100));
            let now = self.screen.pointer()?;
            if !near(now, last) {
                still = Instant::now();
            }
            last = now;
        }
        Ok(true)
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn type_in(&mut self, text: &str, app: &str) -> Result<(), String> {
        let chars: Vec<char> = text.chars().collect();
        for (i, part) in chars.chunks(TYPED_AT_ONCE).enumerate() {
            let done = i * TYPED_AT_ONCE;
            let halt =
                |why: String| format!("{why} ({done} of {} characters were typed)", chars.len());
            if self.stopped() {
                return Err(halt("stopped".into()));
            }
            let front = self
                .screen
                .focused()?
                .ok_or_else(|| halt("no window gets the keys any more".into()))?;
            self.lent(&front, app).map_err(halt)?;
            self.screen.text(&part.iter().collect::<String>())?;
        }
        Ok(())
    }

    /// Does what is asked, and shows the screen. Blocks.
    pub fn follow(&mut self, order: Order) -> Result<Shown, String> {
        let (mut min, mut max) = (Duration::from_millis(250), Duration::from_millis(2500));
        match order {
            Order::Look => (min, max) = (Duration::ZERO, Duration::from_millis(600)),
            Order::Wait { seconds } => {
                let end = Instant::now() + Duration::from_secs(seconds.clamp(1, WAIT_MAX));
                while Instant::now() < end && !self.stopped() {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            Order::Act { act: action, app } => {
                action.check()?;
                if let Action::Key { keys } = &action {
                    if of_the_system(&Combo::parse(keys)?, self.mac) {
                        return Err(format!(
                            "{keys:?} is a shortcut of the system, not of a program. It is refused on the person's \
                             computer. Bring a window to the front with \"focus\""
                        ));
                    }
                }
                if self.person_is_there()? {
                    let mut s = self.show(Duration::ZERO, max)?;
                    s.message = Some(
                        "The person is using the mouse. Your action was NOT done: look at what changed, then decide."
                            .into(),
                    );
                    return Ok(s);
                }
                let w = self.target(&action)?;
                self.lent(&w, &app)?;
                if self.stopped() {
                    return Err("stopped".into());
                }
                if let Action::Type { text } = &action {
                    self.type_in(text, &app)?;
                } else {
                    let view = self.view.take().ok_or("take a screenshot first")?;
                    let r = act(&mut *self.screen, &view, &action);
                    self.view = Some(view);
                    r?;
                }
            }
            Order::Focus { window, app } => {
                let (all, _) = self.windows()?;
                let w = all
                    .iter()
                    .find(|w| w.id == window)
                    .ok_or("no such window (a screenshot lists them)")?;
                self.lent(w, &app)?;
                self.screen.focus(window)?;
            }
        }
        self.show(min, max)
    }

    /// The picture, with what is not lent in black.
    fn picture(&mut self, min: Duration, max: Duration) -> Result<(Frame, Vec<Window>), String> {
        let (mut before, _) = self.windows()?;
        let mut frame = settled(&mut *self.screen, min, max)?;
        let size = self.screen.size()?;
        let mut tries = 0;
        loop {
            let (after, _) = self.windows()?;
            let same = after == before;
            if same || tries == 3 {
                let hidden = |w: &Window| self.rules.refuses(w).is_some();
                // A window that moves while it is taken is black where it was and where it is.
                if !same {
                    frame.hide(size, &before, hidden);
                }
                frame.hide(size, &after, hidden);
                return Ok((frame, after));
            }
            tries += 1;
            before = after;
            frame = self.screen.capture()?;
        }
    }

    fn show(&mut self, min: Duration, max: Duration) -> Result<Shown, String> {
        let (frame, windows) = self.picture(min, max)?;
        let view = View::new(frame, self.screen.size()?)?;
        let front = self.screen.focused()?.map(|w| w.id);
        let pointer = self.screen.pointer()?;
        self.left = Some(pointer);
        let places = windows
            .into_iter()
            .take(WINDOWS_MAX)
            .map(|w| {
                let refused = self.rules.refuses(&w);
                let (x, y) = view.in_picture(Point { x: w.x, y: w.y });
                let (r, b) = view.in_picture(Point {
                    x: w.x + w.w as i32,
                    y: w.y + w.h as i32,
                });
                Place {
                    id: w.id,
                    front: Some(w.id) == front,
                    app: w.app,
                    title: if refused.is_some() {
                        String::new()
                    } else {
                        w.title
                    },
                    refused,
                    at: [x, y, r, b],
                }
            })
            .collect();
        let shown = Shown {
            size: (view.width, view.height),
            pointer: view.in_picture(pointer),
            windows: places,
            message: None,
            jpeg: view.jpeg.clone(),
        };
        self.view = Some(view);
        Ok(shown)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::Button;

    fn win(id: u64, app: &str, title: &str, x: i32, w: u32) -> Window {
        Window {
            id,
            app: app.into(),
            title: title.into(),
            x,
            y: 0,
            w,
            h: 100,
        }
    }

    #[derive(Default)]
    struct Table {
        windows: Vec<Window>,
        done: Vec<String>,
        pointer: Point,
        /// The window that comes to the front after this many calls of `text`.
        steals: Option<(usize, Window)>,
    }

    /// A white screen of 300 by 100 with these windows; the first gets the keys.
    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<Table>>);

    impl Screen for Fake {
        fn size(&mut self) -> Result<(u32, u32), String> {
            Ok((300, 100))
        }
        fn capture(&mut self) -> Result<Frame, String> {
            Ok(Frame {
                width: 300,
                height: 100,
                rgb: vec![255; 300 * 100 * 3],
            })
        }
        fn pointer(&mut self) -> Result<Point, String> {
            Ok(self.0.lock().unwrap().pointer)
        }
        fn move_to(&mut self, p: Point) -> Result<(), String> {
            self.0.lock().unwrap().pointer = p;
            Ok(())
        }
        fn button(&mut self, _: Button, down: bool, _: u32) -> Result<(), String> {
            if down {
                self.0.lock().unwrap().done.push("click".into());
            }
            Ok(())
        }
        fn scroll(&mut self, _: i32, _: i32) -> Result<(), String> {
            Ok(())
        }
        fn press(&mut self, _: &Combo) -> Result<(), String> {
            self.0.lock().unwrap().done.push("key".into());
            Ok(())
        }
        fn text(&mut self, t: &str) -> Result<(), String> {
            let mut g = self.0.lock().unwrap();
            g.done.push(t.into());
            if let Some((1, w)) = g.steals.take() {
                g.windows.insert(0, w);
            }
            Ok(())
        }
        fn windows(&mut self) -> Result<Vec<Window>, String> {
            Ok(self.0.lock().unwrap().windows.clone())
        }
        fn focused(&mut self) -> Result<Option<Window>, String> {
            Ok(self.0.lock().unwrap().windows.first().cloned())
        }
        fn focus(&mut self, id: u64) -> Result<(), String> {
            self.0.lock().unwrap().done.push(format!("focus {id}"));
            Ok(())
        }
    }

    fn lent(windows: Vec<Window>, only: &[&str]) -> (Lent, Fake) {
        let f = Fake::default();
        f.0.lock().unwrap().windows = windows;
        let rules = Rules {
            only: only.iter().map(|s| s.to_string()).collect(),
        };
        let mut l = Lent::new(Box::new(f.clone()), rules, Arc::default());
        l.mac = false;
        (l, f)
    }

    fn order(json: serde_json::Value) -> Order {
        serde_json::from_value(json).unwrap()
    }

    fn click(x: i32, app: &str) -> Order {
        order(
            serde_json::json!({"op": "act", "app": app, "act": {"action": "click", "x": x, "y": 50}}),
        )
    }

    #[test]
    fn what_keeps_secrets_or_answers_for_the_person_is_kept_away() {
        let no = |only: &[&str], app: &str, title: &str| {
            let only = only.iter().map(|s| s.to_string()).collect();
            Rules { only }.refuses(&win(1, app, title, 0, 1)).is_some()
        };
        for app in [
            "KeePassXC",
            "1Password 8",
            "Bitwarden",
            "Trousseaux d’accès",
            "SecurityAgent",
            "Mots de passe",
        ] {
            assert!(no(&[], app, "x") && no(&[app], app, "x"), "{app}");
        }
        for app in [
            "Terminal",
            "iTerm2",
            "XTerm",
            "Gnome-terminal",
            "System Settings",
            "Warp",
            "Réglages Système",
        ] {
            assert!(no(&[], app, "x") && !no(&[app], app, "x"), "{app}");
        }
        for app in [
            "Firefox",
            "Compass",
            "Football Manager",
            "Finder",
            "Numbers",
            "TextEdit",
        ] {
            assert!(
                !no(&[], app, "Neon lights") && no(&["Safari"], app, "x"),
                "{app}"
            );
        }
        assert!(!no(&["safa"], "Safari", "News"));
        for title in [
            "Tri des photos · Neo — Mozilla Firefox",
            "Neo - Google Chrome",
            "… Neo — Mozilla Firefox",
            "● Approbation requise · Tri des photos - Google Chrome",
            "Neo",
        ] {
            assert!(
                no(&[], "Firefox", title) && no(&["Firefox"], "Firefox", title),
                "{title}"
            );
        }
    }

    #[test]
    fn the_shortcuts_of_the_system_are_refused() {
        let of = |s: &str, mac| of_the_system(&Combo::parse(s).unwrap(), mac);
        for s in ["super+l", "ctrl+alt+t", "alt+tab", "alt+F2"] {
            assert!(of(s, false), "{s}");
        }
        for s in [
            "ctrl+s",
            "ctrl+Left",
            "alt+F4",
            "ctrl+shift+t",
            "F2",
            "Return",
        ] {
            assert!(!of(s, false), "{s}");
        }
        for s in [
            "cmd+space",
            "cmd+tab",
            "cmd+ctrl+q",
            "cmd+shift+q",
            "ctrl+Up",
        ] {
            assert!(of(s, true), "{s}");
        }
        for s in ["cmd+s", "cmd+shift+z", "alt+Left", "cmd+w"] {
            assert!(!of(s, true), "{s}");
        }
    }

    #[test]
    fn an_action_is_done_only_where_the_person_agreed() {
        let windows = || {
            vec![
                win(1, "Firefox", "News", 0, 100),
                win(2, "KeePassXC", "vault of me", 100, 100),
                win(3, "Gedit", "a.txt", 200, 90),
            ]
        };
        let (mut l, f) = lent(windows(), &[]);
        assert!(l
            .follow(click(50, "Firefox"))
            .unwrap_err()
            .contains("screenshot first"));
        let s = l.follow(Order::Look).unwrap();
        assert_eq!((s.size, s.windows.len()), ((300, 100), 3));
        assert!(s.windows[0].front && s.windows[0].refused.is_none());
        assert!(s.windows[1].refused.is_some() && s.windows[1].title.is_empty());
        assert_eq!(s.windows[2].at, [200, 0, 290, 100]);
        // Its place is black, the others are not.
        let img = image::load_from_memory(&s.jpeg).unwrap().to_rgb8();
        assert!(img.get_pixel(150, 50).0[0] < 10 && img.get_pixel(50, 50).0[0] > 240);

        l.follow(click(50, "Firefox")).unwrap();
        assert!(l
            .follow(click(50, "Gedit"))
            .unwrap_err()
            .contains("the screen changed"));
        assert!(l
            .follow(click(150, "KeePassXC"))
            .unwrap_err()
            .contains("not lent"));
        assert!(l
            .follow(click(295, "Gedit"))
            .unwrap_err()
            .contains("no window at this place"));
        let drag = order(serde_json::json!({"op": "act", "app": "Firefox",
            "act": {"action": "drag", "x": 50, "y": 5, "to_x": 250, "to_y": 5}}));
        assert!(l.follow(drag).unwrap_err().contains("one program"));
        let focus = |w: u64, app: &str| Order::Focus {
            window: w,
            app: app.into(),
        };
        assert!(l.follow(focus(2, "KeePassXC")).is_err());
        assert!(l.follow(focus(3, "Firefox")).is_err());
        l.follow(focus(3, "Gedit")).unwrap();
        assert_eq!(f.0.lock().unwrap().done, ["click", "focus 3"]);
    }

    #[test]
    fn a_long_text_stops_when_another_window_gets_the_keys() {
        let (mut l, f) = lent(vec![win(1, "Gedit", "a", 0, 300)], &[]);
        l.follow(Order::Look).unwrap();
        f.0.lock().unwrap().steals = Some((1, win(2, "Firefox", "chat", 0, 50)));
        let long = "x".repeat(100);
        let o = |app: &str| {
            order(
                serde_json::json!({"op": "act", "app": app, "act": {"action": "type", "text": long}}),
            )
        };
        let e = l.follow(o("Gedit")).unwrap_err();
        assert!(e.contains("40 of 100"), "{e}");
        assert_eq!(f.0.lock().unwrap().done.len(), 1);
        l.stop.store(true, Ordering::Relaxed);
        assert!(l.follow(o("Firefox")).unwrap_err().contains("stopped"));
    }

    #[test]
    fn a_person_who_moves_the_mouse_is_left_alone() {
        let (mut l, f) = lent(vec![win(1, "Gedit", "a", 0, 300)], &[]);
        l.follow(Order::Look).unwrap();
        f.0.lock().unwrap().pointer = Point { x: 200, y: 80 };
        let s = l.follow(click(50, "Gedit")).unwrap();
        assert!(s.message.unwrap().contains("NOT done"));
        assert!(f.0.lock().unwrap().done.is_empty());
        assert!(l.follow(click(50, "Gedit")).unwrap().message.is_none());
        assert_eq!(f.0.lock().unwrap().done, ["click"]);
    }
}
