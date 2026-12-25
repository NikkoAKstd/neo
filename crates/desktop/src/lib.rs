//! A screen an agent looks at and acts on: what it shows, its mouse and its keyboard.
//!
//! Two uses share this crate: the isolated desktop the tool daemon runs (`neo_tools::daemon::desktop`),
//! and the person's own computer, which `neo computer share` lends. Neither decision (what may be done,
//! who agreed) is made here.
//!
//! - [`Screen`] is the driver: X11 on Linux ([`x11`]), CoreGraphics on macOS ([`macos`]);
//! - [`View`] is what the model sees: a picture of at most [`VIEW_MAX`] pixels a side, whose
//!   coordinates are those it answers with;
//! - [`Action`] is what it may ask, and [`act`] does it;
//! - [`lend`] is what a person's own computer lets an agent see and touch.

mod action;
mod keys;
pub mod lend;
mod view;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "linux")]
pub mod wm;
#[cfg(target_os = "linux")]
pub mod x11;

pub use action::{act, Action, Direction, TEXT_MAX};
pub use keys::{Combo, Key, Modifier};
pub use view::{Frame, View, VIEW_MAX};

/// A place on the screen, in the units of the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    #[default]
    Left,
    Middle,
    Right,
}

/// A window on the screen.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Window {
    pub id: u64,
    /// The program: its class on X11, its name on macOS.
    pub app: String,
    pub title: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Window {
    pub fn holds(&self, p: Point) -> bool {
        let (r, b) = (self.x + self.w as i32, self.y + self.h as i32);
        (self.x..r).contains(&p.x) && (self.y..b).contains(&p.y)
    }
}

/// One screen. The errors are for the person and the model.
pub trait Screen: Send {
    /// Its size, in the units of the pointer.
    fn size(&mut self) -> Result<(u32, u32), String>;
    /// What it shows now; a frame may hold more pixels than [`Screen::size`] (a Retina screen).
    fn capture(&mut self) -> Result<Frame, String>;
    fn pointer(&mut self) -> Result<Point, String>;
    fn move_to(&mut self, p: Point) -> Result<(), String>;
    /// `count`: the rank of this press in a double or triple click.
    fn button(&mut self, b: Button, down: bool, count: u32) -> Result<(), String>;
    /// `dx`, `dy`: notches of the wheel, right and down.
    fn scroll(&mut self, dx: i32, dy: i32) -> Result<(), String>;
    fn press(&mut self, combo: &Combo) -> Result<(), String>;
    fn text(&mut self, text: &str) -> Result<(), String>;
    /// The windows on the screen, the front one first.
    fn windows(&mut self) -> Result<Vec<Window>, String>;
    /// The window that gets the keys.
    fn focused(&mut self) -> Result<Option<Window>, String>;
    /// Brings a window to the front.
    fn focus(&mut self, id: u64) -> Result<(), String>;
}

/// A picture once the screen has stopped changing, or `max` after the first. Blocks.
pub fn settled(
    screen: &mut dyn Screen,
    min: std::time::Duration,
    max: std::time::Duration,
) -> Result<Frame, String> {
    let start = std::time::Instant::now();
    std::thread::sleep(min);
    let mut last = screen.capture()?;
    while start.elapsed() < max {
        std::thread::sleep(std::time::Duration::from_millis(150));
        let now = screen.capture()?;
        if now == last {
            break;
        }
        last = now;
    }
    Ok(last)
}

/// The screen of the person's computer, or why it cannot be used.
pub fn own_screen() -> Result<Box<dyn Screen>, String> {
    #[cfg(target_os = "macos")]
    {
        macos::Mac::open().map(|m| Box::new(m) as Box<dyn Screen>)
    }
    #[cfg(target_os = "linux")]
    {
        // Under Wayland an X11 client sees and moves only what runs in XWayland: better refuse.
        if std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland")
        {
            return Err(
                "this desktop runs on Wayland, which lets no program see or control the screen \
                 this way: log in with an X11 (Xorg) session"
                    .into(),
            );
        }
        x11::X11::open(None).map(|x| Box::new(x) as Box<dyn Screen>)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Err("only Linux (X11) and macOS screens can be shared".into())
    }
}
