//! The window manager of an isolated desktop. Without one, windows pile up in a corner and get no keys.
//!
//! It does what suits a reader of pictures: an ordinary window fills the screen, a dialog is centred at its own
//! size, the last one opened is in front and has the keyboard, a click brings a window forward. No decoration: windows
//! are closed and switched with [`crate::x11::X11::close`] and [`crate::Screen::focus`].

use x11rb::connection::Connection;
use x11rb::errors::ConnectionError;
use x11rb::properties::WmSizeHints;
use x11rb::protocol::xproto::{
    Allow, AtomEnum, ButtonIndex, ChangeWindowAttributesAux, ClientMessageEvent,
    ConfigureNotifyEvent, ConfigureRequestEvent, ConfigureWindowAux, ConnectionExt as _,
    CreateWindowAux, EventMask, GrabMode, InputFocus, ModMask, PropMode, StackMode, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME, NONE};

use crate::x11::{connect, ignore_gone, Access, Atoms};

struct Client {
    window: u32,
    /// Fills the screen, whatever it asks.
    full: bool,
}

struct Wm {
    conn: RustConnection,
    root: u32,
    size: (u16, u16),
    atoms: Atoms,
    /// The last one is in front.
    clients: Vec<Client>,
}

type Done = Result<(), ConnectionError>;

/// Manages the windows of the display until it closes: on a thread of its own. `ready` is called once it can.
pub fn run(access: &Access<'_>, ready: impl FnOnce()) -> Result<(), String> {
    let (conn, screen) = connect(Some(access))?;
    let lost = |e: ConnectionError| format!("the window manager stopped: {e}");
    let s = &conn.setup().roots[screen];
    let (root, size) = (s.root, (s.width_in_pixels, s.height_in_pixels));
    let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    conn.change_window_attributes(
        root,
        &ChangeWindowAttributesAux::new()
            .event_mask(mask)
            .background_pixel(0x0020_2830),
    )
    .map_err(lost)?
    .check()
    .map_err(|_| "this display already has a window manager".to_string())?;
    let atoms = Atoms::new(&conn)
        .map_err(lost)?
        .reply()
        .map_err(|e| e.to_string())?;
    let mut wm = Wm {
        conn,
        root,
        size,
        atoms,
        clients: Vec::new(),
    };
    wm.announce().map_err(lost)?;
    ready();
    loop {
        let ev = wm.conn.wait_for_event().map_err(lost)?;
        wm.on(ev).map_err(lost)?;
        wm.conn.flush().map_err(lost)?;
    }
}

impl Wm {
    fn announce(&self) -> Done {
        let (c, a) = (&self.conn, &self.atoms);
        c.clear_area(false, self.root, 0, 0, 0, 0)?;
        let Ok(check) = c.generate_id() else {
            return Ok(());
        };
        c.create_window(
            COPY_DEPTH_FROM_PARENT,
            check,
            self.root,
            -1,
            -1,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            COPY_FROM_PARENT,
            &CreateWindowAux::new(),
        )?;
        for w in [self.root, check] {
            c.change_property32(
                PropMode::REPLACE,
                w,
                a._NET_SUPPORTING_WM_CHECK,
                AtomEnum::WINDOW,
                &[check],
            )?;
        }
        c.change_property8(
            PropMode::REPLACE,
            check,
            a._NET_WM_NAME,
            a.UTF8_STRING,
            b"neo",
        )?;
        c.change_property32(
            PropMode::REPLACE,
            self.root,
            a._NET_SUPPORTED,
            AtomEnum::ATOM,
            &[
                a._NET_ACTIVE_WINDOW,
                a._NET_CLIENT_LIST,
                a._NET_CLIENT_LIST_STACKING,
                a._NET_CLOSE_WINDOW,
                a._NET_WM_NAME,
                a._NET_WM_STATE,
                a._NET_WM_STATE_FULLSCREEN,
                a._NET_WM_STATE_MAXIMIZED_HORZ,
                a._NET_WM_STATE_MAXIMIZED_VERT,
                a._NET_WM_WINDOW_TYPE,
                a._NET_WORKAREA,
            ],
        )?;
        let (w, h) = (u32::from(self.size.0), u32::from(self.size.1));
        c.change_property32(
            PropMode::REPLACE,
            self.root,
            a._NET_WORKAREA,
            AtomEnum::CARDINAL,
            &[0, 0, w, h],
        )?;
        c.flush()
    }

    fn atoms_of(&self, w: u32, property: u32) -> Vec<u32> {
        self.conn
            .get_property(false, w, property, AtomEnum::ATOM, 0, 32)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(Iterator::collect))
            .unwrap_or_default()
    }

    /// Whether a window is one to work in, and not a dialog, a palette or a splash screen.
    fn is_main(&self, w: u32) -> bool {
        let a = &self.atoms;
        let transient = self
            .conn
            .get_property(false, w, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::ANY, 0, 1)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|r| r.length > 0);
        let kinds = self.atoms_of(w, a._NET_WM_WINDOW_TYPE);
        let small = [
            a._NET_WM_WINDOW_TYPE_DIALOG,
            a._NET_WM_WINDOW_TYPE_SPLASH,
            a._NET_WM_WINDOW_TYPE_UTILITY,
        ];
        // A window that cannot be resized would leave its content in a corner.
        let fixed = WmSizeHints::get_normal_hints(&self.conn, w)
            .ok()
            .and_then(|c| c.reply().ok().flatten())
            .is_some_and(|h| h.max_size.is_some() && h.max_size == h.min_size);
        !transient && !fixed && !kinds.iter().any(|k| small.contains(k))
    }

    fn on(&mut self, ev: Event) -> Done {
        match ev {
            Event::MapRequest(e) => self.open(e.window),
            Event::ConfigureRequest(e) => self.configure(&e),
            Event::UnmapNotify(e) => self.forget(e.window),
            Event::DestroyNotify(e) => self.forget(e.window),
            Event::ButtonPress(e) => {
                self.front(e.event)?;
                // The click then goes to the window.
                self.conn.allow_events(Allow::REPLAY_POINTER, e.time)?;
                Ok(())
            }
            Event::ClientMessage(e) if e.type_ == self.atoms._NET_ACTIVE_WINDOW => {
                self.front(e.window)
            }
            Event::ClientMessage(e) if e.type_ == self.atoms._NET_CLOSE_WINDOW => {
                self.close(e.window)
            }
            _ => Ok(()),
        }
    }

    fn open(&mut self, w: u32) -> Done {
        if self.clients.iter().any(|c| c.window == w) {
            self.conn.map_window(w)?;
            return self.front(w);
        }
        let (sw, sh) = (u32::from(self.size.0), u32::from(self.size.1));
        let full = self.is_main(w);
        let place = if full {
            ConfigureWindowAux::new().x(0).y(0).width(sw).height(sh)
        } else {
            let g = self.conn.get_geometry(w)?.reply().ok();
            let (gw, gh) = g.map_or((sw / 2, sh / 2), |g| {
                (u32::from(g.width).min(sw), u32::from(g.height).min(sh))
            });
            ConfigureWindowAux::new()
                .x(((sw - gw) / 2) as i32)
                .y(((sh - gh) / 2) as i32)
                .width(gw)
                .height(gh)
        };
        let black = ChangeWindowAttributesAux::new().border_pixel(0);
        self.conn.change_window_attributes(w, &black)?;
        // A dialog has the colour of the window behind it: a line tells them apart.
        let border = u32::from(!full);
        self.conn.configure_window(w, &place.border_width(border))?;
        if full {
            self.conn.change_property32(
                PropMode::REPLACE,
                w,
                self.atoms._NET_WM_STATE,
                AtomEnum::ATOM,
                &[
                    self.atoms._NET_WM_STATE_MAXIMIZED_HORZ,
                    self.atoms._NET_WM_STATE_MAXIMIZED_VERT,
                ],
            )?;
        }
        self.conn.change_property32(
            PropMode::REPLACE,
            w,
            self.atoms.WM_STATE,
            self.atoms.WM_STATE,
            &[1, NONE],
        )?;
        ignore_gone(self.conn.map_window(w)?.check())?;
        self.clients.push(Client { window: w, full });
        self.front(w)
    }

    fn configure(&self, e: &ConfigureRequestEvent) -> Done {
        if self.clients.iter().any(|c| c.window == e.window && c.full) {
            // It keeps the screen; it must still be told where it is.
            let ev = ConfigureNotifyEvent {
                response_type: x11rb::protocol::xproto::CONFIGURE_NOTIFY_EVENT,
                sequence: 0,
                event: e.window,
                window: e.window,
                above_sibling: NONE,
                x: 0,
                y: 0,
                width: self.size.0,
                height: self.size.1,
                border_width: 0,
                override_redirect: false,
            };
            self.conn
                .send_event(false, e.window, EventMask::STRUCTURE_NOTIFY, ev)?;
            return Ok(());
        }
        let aux = ConfigureWindowAux::from_configure_request(e);
        ignore_gone(self.conn.configure_window(e.window, &aux)?.check())
    }

    /// In front, with the keyboard. The others take the next click on them as a wish to come forward.
    fn front(&mut self, w: u32) -> Done {
        let Some(i) = self.clients.iter().position(|c| c.window == w) else {
            return Ok(());
        };
        let c = self.clients.remove(i);
        self.clients.push(c);
        for c in &self.clients {
            if c.window == w {
                self.conn
                    .ungrab_button(ButtonIndex::ANY, c.window, ModMask::ANY)?;
            } else {
                self.conn.grab_button(
                    false,
                    c.window,
                    EventMask::BUTTON_PRESS,
                    GrabMode::SYNC,
                    GrabMode::ASYNC,
                    NONE,
                    NONE,
                    ButtonIndex::ANY,
                    ModMask::ANY,
                )?;
            }
        }
        let up = ConfigureWindowAux::new().stack_mode(StackMode::ABOVE);
        self.conn.configure_window(w, &up)?;
        self.conn
            .set_input_focus(InputFocus::POINTER_ROOT, w, CURRENT_TIME)?;
        if self.speaks(w, self.atoms.WM_TAKE_FOCUS) {
            self.tell(w, self.atoms.WM_TAKE_FOCUS)?;
        }
        self.list(w)
    }

    fn speaks(&self, w: u32, protocol: u32) -> bool {
        self.atoms_of(w, self.atoms.WM_PROTOCOLS)
            .contains(&protocol)
    }

    fn tell(&self, w: u32, protocol: u32) -> Done {
        let data = [protocol, CURRENT_TIME, 0, 0, 0];
        let ev = ClientMessageEvent::new(32, w, self.atoms.WM_PROTOCOLS, data);
        self.conn.send_event(false, w, EventMask::NO_EVENT, ev)?;
        Ok(())
    }

    fn close(&self, w: u32) -> Done {
        if !self.clients.iter().any(|c| c.window == w) {
            return Ok(());
        }
        if self.speaks(w, self.atoms.WM_DELETE_WINDOW) {
            self.tell(w, self.atoms.WM_DELETE_WINDOW)
        } else {
            self.conn.kill_client(w)?;
            Ok(())
        }
    }

    fn forget(&mut self, w: u32) -> Done {
        let was_front = self.clients.last().is_some_and(|c| c.window == w);
        self.clients.retain(|c| c.window != w);
        match self.clients.last() {
            Some(c) if was_front => {
                let next = c.window;
                self.front(next)
            }
            Some(c) => self.list(c.window),
            None => self.list(NONE),
        }
    }

    fn list(&self, active: u32) -> Done {
        let all: Vec<u32> = self.clients.iter().map(|c| c.window).collect();
        for (atom, value) in [
            (self.atoms._NET_CLIENT_LIST, all.as_slice()),
            (self.atoms._NET_CLIENT_LIST_STACKING, all.as_slice()),
            (self.atoms._NET_ACTIVE_WINDOW, &[active]),
        ] {
            self.conn.change_property32(
                PropMode::REPLACE,
                self.root,
                atom,
                AtomEnum::WINDOW,
                value,
            )?;
        }
        Ok(())
    }
}
