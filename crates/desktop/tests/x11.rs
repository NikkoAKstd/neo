//! With a real X server (`Xvfb`) and a real program (`xterm`). Without them the tests are skipped
//! (`neo_testkit::skip`).
#![cfg(target_os = "linux")]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use neo_desktop::x11::{xauthority, Access, X11};
use neo_desktop::{act, Action, Screen, View, Window};

const COOKIE: [u8; 16] = [7; 16];

struct Display {
    server: Child,
    programs: Vec<Child>,
    dir: PathBuf,
    number: String,
}

impl Drop for Display {
    fn drop(&mut self) {
        for p in self.programs.iter_mut().chain([&mut self.server]) {
            let _ = p.kill();
            let _ = p.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Display {
    fn start(name: &str) -> Option<Display> {
        if !["/usr/bin/Xvfb", "/usr/bin/xterm"]
            .iter()
            .all(|p| Path::new(p).exists())
        {
            neo_testkit::skip("Xvfb and xterm are needed");
            return None;
        }
        let dir = std::env::temp_dir().join(format!("neo-x11-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("auth"), xauthority(&COOKIE)).unwrap();
        let mut server = Command::new("/usr/bin/Xvfb")
            .args([
                "-displayfd",
                "1",
                "-screen",
                "0",
                "800x600x24",
                "-nolisten",
                "tcp",
                "-auth",
            ])
            .arg(dir.join("auth"))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut number = String::new();
        let mut out = server.stdout.take().unwrap();
        let mut b = [0u8; 1];
        while out.read(&mut b).unwrap() == 1 && b[0] != b'\n' {
            number.push(b[0] as char);
        }
        let d = Display {
            server,
            programs: Vec::new(),
            dir,
            number,
        };
        let socket = d.socket();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let access = Access {
                socket: &socket,
                cookie: &COOKIE,
            };
            let _ = neo_desktop::wm::run(&access, || tx.send(()).unwrap());
        });
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        Some(d)
    }

    fn socket(&self) -> PathBuf {
        PathBuf::from(format!("/tmp/.X11-unix/X{}", self.number))
    }

    fn open(&self) -> X11 {
        X11::open(Some(&Access {
            socket: &self.socket(),
            cookie: &COOKIE,
        }))
        .unwrap()
    }

    /// An xterm that writes what is typed in it to `file`.
    fn xterm(&mut self, title: &str, file: &str) -> PathBuf {
        let to = self.dir.join(file);
        let run = format!("stty -echo; cat > {}", to.display());
        let child = Command::new("/usr/bin/xterm")
            .args(["-u8", "-T", title, "-e", "/bin/sh", "-c", &run])
            .env("DISPLAY", format!(":{}", self.number))
            .env("XAUTHORITY", self.dir.join("auth"))
            .env("LANG", "C.UTF-8")
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        self.programs.push(child);
        to
    }
}

fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn titled(x: &mut X11, title: &str) -> Option<Window> {
    x.windows().unwrap().into_iter().find(|w| w.title == title)
}

fn act_on(x: &mut X11, json: &str) {
    let size = x.size().unwrap();
    let view = View::new(x.capture().unwrap(), size).unwrap();
    let a: Action = serde_json::from_str(json).unwrap();
    act(x, &view, &a).unwrap();
}

#[test]
fn a_person_s_gestures_reach_the_program() {
    let Some(mut d) = Display::start("type") else {
        return;
    };
    let mut x = d.open();
    assert_eq!(x.size().unwrap(), (800, 600));
    let first = d.xterm("first", "one.txt");
    let w = until("the first window", || titled(&mut x, "first"));
    // It fills the screen.
    assert_eq!(
        (w.x, w.y, w.w, w.h, w.app.as_str()),
        (0, 0, 800, 600, "XTerm")
    );
    until("the program", || first.exists().then_some(()));

    let text = "Été 2026: 100 € ~ {ok} 你好 ŒUVRE Ж";
    act_on(
        &mut x,
        &serde_json::json!({"action": "type", "text": format!("{text}\n")}).to_string(),
    );
    until("the text", || {
        std::fs::read_to_string(&first)
            .ok()
            .filter(|s| *s == format!("{text}\n"))
    });

    // A second window comes in front and gets the keys; the first comes back when asked.
    let second = d.xterm("second", "two.txt");
    until("the second window", || {
        x.focused().unwrap().filter(|w| w.title == "second")
    });
    until("the program", || second.exists().then_some(()));
    act_on(&mut x, r#"{"action":"type","text":"two\n"}"#);
    until("its text", || {
        std::fs::read_to_string(&second)
            .ok()
            .filter(|s| s == "two\n")
    });
    x.focus(w.id).unwrap();
    until("the first in front", || {
        x.focused().unwrap().filter(|w| w.title == "first")
    });
    act_on(&mut x, r#"{"action":"click","x":400,"y":300}"#);
    assert_eq!(x.pointer().unwrap(), neo_desktop::Point { x: 400, y: 300 });
    // Ctrl+D ends `cat`, which closes the window: the second is back.
    act_on(&mut x, r#"{"action":"key","keys":"ctrl+d"}"#);
    until("the first closed", || {
        titled(&mut x, "first").is_none().then_some(())
    });
    until("the second back", || {
        x.focused().unwrap().filter(|w| w.title == "second")
    });

    let left = titled(&mut x, "second").unwrap();
    x.close(left.id).unwrap();
    until("no window", || {
        x.windows().unwrap().is_empty().then_some(())
    });
    assert_eq!(x.focused().unwrap(), None);
}

#[test]
fn the_picture_is_what_the_screen_shows_and_needs_the_cookie() {
    let Some(mut d) = Display::start("see") else {
        return;
    };
    let bad = Access {
        socket: &d.socket(),
        cookie: &[1; 16],
    };
    assert!(X11::open(Some(&bad)).is_err());
    let mut x = d.open();
    let empty = x.capture().unwrap();
    assert_eq!(empty.rgb[..3], [0x20, 0x28, 0x30], "the background");
    d.xterm("secret", "s.txt");
    until("the window", || titled(&mut x, "secret"));
    let mut shown = until("its pixels", || {
        Some(x.capture().unwrap()).filter(|f| *f != empty)
    });
    assert!(shown.rgb.contains(&255));
    let windows = x.windows().unwrap();
    shown.hide((800, 600), &windows, |w| w.app == "XTerm");
    assert!(shown.rgb.iter().all(|b| *b == 0));
}

/// Two windows that the window manager does not see: one lets the clicks through, as what a compositor lays over the
/// screen; the other is a menu without a name.
#[test]
fn a_real_screen_is_lent_with_its_rules() {
    use neo_desktop::lend::{Lent, Order, Rules};
    use x11rb::connection::Connection as _;
    use x11rb::protocol::shape::{self, ConnectionExt as _};
    use x11rb::protocol::xproto::*;
    use x11rb::wrapper::ConnectionExt as _;

    let Some(mut d) = Display::start("lend") else {
        return;
    };
    let mut x = d.open();
    let to = d.xterm("notes", "lent.txt");
    until("the window", || titled(&mut x, "notes"));
    until("the program", || to.exists().then_some(()));

    std::env::set_var("XAUTHORITY", d.dir.join("auth"));
    let (c, n) = x11rb::connect(Some(&format!(":{}", d.number))).unwrap();
    let root = c.setup().roots[n].root;
    let window = |x, y, w, h| {
        let id = c.generate_id().unwrap();
        let aux = CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(0xffffff);
        let class = WindowClass::INPUT_OUTPUT;
        c.create_window(0, id, root, x, y, w, h, 0, class, 0, &aux)
            .unwrap();
        id
    };
    let menu = window(10, 10, 50, 50);
    let over = window(0, 0, 800, 600);
    let none = shape::SO::SET;
    c.shape_rectangles(
        none,
        shape::SK::INPUT,
        ClipOrdering::UNSORTED,
        over,
        0,
        0,
        &[],
    )
    .unwrap();
    c.map_window(menu).unwrap();
    c.map_window(over).unwrap();
    c.sync().unwrap();

    let lent = |only: &[&str]| {
        let only = only.iter().map(|s| s.to_string()).collect();
        Lent::new(Box::new(d.open()), Rules { only }, Default::default())
    };
    // A terminal is black unless it is named.
    let s = lent(&[]).follow(Order::Look).unwrap();
    assert!(
        s.windows.iter().all(|w| w.refused.is_some()),
        "{:?}",
        s.windows
    );
    let mut l = lent(&["xterm"]);
    let s = l.follow(Order::Look).unwrap();
    let seen: Vec<_> = s.windows.iter().map(|w| (w.app.as_str(), w.at)).collect();
    assert_eq!(
        seen,
        [("XTerm", [10, 10, 60, 60]), ("XTerm", [0, 0, 800, 600])]
    );
    let typed = serde_json::json!({"op": "act", "app": "XTerm", "act": {"action": "type", "text": "bonjour\n"}});
    l.follow(serde_json::from_value(typed).unwrap()).unwrap();
    until("the text", || {
        std::fs::read_to_string(&to)
            .ok()
            .filter(|t| t == "bonjour\n")
    });
}
