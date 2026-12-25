//! The main screen of a Mac: pictures by `screencapture`, mouse and keys by CoreGraphics events.
//!
//! macOS asks two permissions for the application that runs this program (the terminal): Screen Recording and
//! Accessibility, in System Settings, Privacy & Security.

use std::collections::HashMap;
use std::ffi::c_void;
use std::process::{Command, Stdio};
use std::time::Duration;

use core_foundation::base::{CFType, TCFType};
use core_foundation::data::CFData;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_graphics::display::CGDisplay;
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, EventField,
    ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::{CGPoint, CGRect};
use core_graphics::window::{
    copy_window_info, kCGNullWindowID, kCGWindowBounds, kCGWindowLayer,
    kCGWindowListExcludeDesktopElements, kCGWindowListOptionOnScreenOnly, kCGWindowName,
    kCGWindowNumber, kCGWindowOwnerName,
};

use crate::{Button, Combo, Frame, Key, Modifier, Point, Screen, Window};

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: CFStringRef;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut c_void;
    fn TISGetInputSourceProperty(source: *mut c_void, key: CFStringRef) -> *const c_void;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        layout: *const c_void,
        key: u16,
        action: u16,
        modifiers: u32,
        keyboard: u32,
        options: u32,
        dead: *mut u32,
        max: usize,
        len: *mut usize,
        out: *mut u16,
    ) -> i32;
}

const SCREENCAPTURE: &str = "/usr/sbin/screencapture";
const PRIVACY: &str = "System Settings, Privacy & Security";

pub struct Mac {
    /// The key of each character on the current layout, without a modifier: shortcuts go by keys, and `cmd+a` is not
    /// at the same place on an AZERTY keyboard.
    keys: HashMap<char, u16>,
    /// Buttons held, to send drags and not moves.
    held: Option<Button>,
}

fn layout() -> HashMap<char, u16> {
    let mut keys = HashMap::new();
    // SAFETY: the source is released below; the data of its layout belongs to it and is only read before.
    unsafe {
        let source = TISCopyCurrentKeyboardLayoutInputSource();
        if source.is_null() {
            return keys;
        }
        let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        if !data.is_null() {
            let data = CFData::wrap_under_get_rule(data.cast());
            for key in 0u16..128 {
                let (mut dead, mut len, mut out) = (0u32, 0usize, [0u16; 4]);
                let r = UCKeyTranslate(
                    data.bytes().as_ptr().cast(),
                    key,
                    0,
                    0,
                    u32::from(LMGetKbdType()),
                    1,
                    &mut dead,
                    out.len(),
                    &mut len,
                    out.as_mut_ptr(),
                );
                if r == 0 && len == 1 {
                    if let Some(c) = char::from_u32(u32::from(out[0])) {
                        keys.entry(c).or_insert(key);
                    }
                }
            }
        }
        core_foundation::base::CFRelease(source.cast_const().cast());
    }
    keys
}

fn source() -> Result<CGEventSource, String> {
    CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .map_err(|()| "macOS refused an input event".to_string())
}

fn refused(_: ()) -> String {
    "macOS refused an input event".into()
}

fn button_of(b: Button) -> (CGMouseButton, CGEventType, CGEventType, CGEventType) {
    match b {
        Button::Left => (
            CGMouseButton::Left,
            CGEventType::LeftMouseDown,
            CGEventType::LeftMouseUp,
            CGEventType::LeftMouseDragged,
        ),
        Button::Right => (
            CGMouseButton::Right,
            CGEventType::RightMouseDown,
            CGEventType::RightMouseUp,
            CGEventType::RightMouseDragged,
        ),
        Button::Middle => (
            CGMouseButton::Center,
            CGEventType::OtherMouseDown,
            CGEventType::OtherMouseUp,
            CGEventType::OtherMouseDragged,
        ),
    }
}

fn key_code(k: Key) -> Option<u16> {
    const F: [u16; 12] = [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111];
    Some(match k {
        Key::Char(_) => return None,
        Key::Enter => 36,
        Key::Tab => 48,
        Key::Space => 49,
        Key::Backspace => 51,
        Key::Escape => 53,
        Key::Delete => 117,
        Key::Insert => 114,
        Key::Home => 115,
        Key::End => 119,
        Key::PageUp => 116,
        Key::PageDown => 121,
        Key::Left => 123,
        Key::Right => 124,
        Key::Down => 125,
        Key::Up => 126,
        Key::F(n) => *F.get(usize::from(n).checked_sub(1)?)?,
    })
}

impl Mac {
    /// Call it from the main thread: the keyboard layout is only readable there.
    pub fn open() -> Result<Mac, String> {
        // SAFETY: calls without arguments.
        unsafe {
            if !CGPreflightScreenCaptureAccess() {
                CGRequestScreenCaptureAccess();
                return Err(format!(
                    "macOS does not let this terminal see the screen: allow it in {PRIVACY}, \
                     Screen Recording, then restart it"
                ));
            }
            if !AXIsProcessTrusted() {
                return Err(format!(
                    "macOS does not let this terminal use the mouse and the keyboard: allow it in \
                     {PRIVACY}, Accessibility"
                ));
            }
        }
        Ok(Mac {
            keys: layout(),
            held: None,
        })
    }

    fn at(&self) -> Result<CGPoint, String> {
        Ok(CGEvent::new(source()?).map_err(refused)?.location())
    }

    fn key(&self, code: u16, flags: CGEventFlags) -> Result<(), String> {
        for down in [true, false] {
            let e = CGEvent::new_keyboard_event(source()?, code, down).map_err(refused)?;
            e.set_flags(flags);
            e.post(CGEventTapLocation::HID);
            std::thread::sleep(Duration::from_millis(8));
        }
        Ok(())
    }

    fn write(&self, s: &str) -> Result<(), String> {
        for down in [true, false] {
            let e = CGEvent::new_keyboard_event(source()?, 0, down).map_err(refused)?;
            e.set_flags(CGEventFlags::CGEventFlagNull);
            e.set_string(s);
            e.post(CGEventTapLocation::HID);
            std::thread::sleep(Duration::from_millis(8));
        }
        Ok(())
    }
}

fn number(d: &CFDictionary<CFString, CFType>, key: CFStringRef) -> Option<i64> {
    // SAFETY: a constant string of the system.
    let key = unsafe { CFString::wrap_under_get_rule(key) };
    d.find(&key)?.downcast::<CFNumber>()?.to_i64()
}

fn string(d: &CFDictionary<CFString, CFType>, key: CFStringRef) -> String {
    // SAFETY: as above.
    let key = unsafe { CFString::wrap_under_get_rule(key) };
    d.find(&key)
        .and_then(|v| v.downcast::<CFString>())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// The windows on the screen with their layer, the front one first.
fn layered() -> Vec<(i64, Window)> {
    let options = kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements;
    let Some(list) = copy_window_info(options, kCGNullWindowID) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            // SAFETY: `CGWindowListCopyWindowInfo` gives an array of dictionaries, alive as long as `list`;
            // the keys are constants of the system.
            unsafe {
                let d: CFDictionary<CFString, CFType> =
                    CFDictionary::wrap_under_get_rule(*item as CFDictionaryRef);
                let bounds = CFString::wrap_under_get_rule(kCGWindowBounds);
                let bounds = d.find(&bounds)?.downcast::<CFDictionary>()?;
                let r = CGRect::from_dict_representation(&bounds)?;
                let w = Window {
                    id: u64::try_from(number(&d, kCGWindowNumber)?).ok()?,
                    app: string(&d, kCGWindowOwnerName),
                    title: string(&d, kCGWindowName).chars().take(200).collect(),
                    x: r.origin.x as i32,
                    y: r.origin.y as i32,
                    w: r.size.width as u32,
                    h: r.size.height as u32,
                };
                Some((number(&d, kCGWindowLayer).unwrap_or(0), w))
            }
        })
        .collect()
}

impl Screen for Mac {
    fn size(&mut self) -> Result<(u32, u32), String> {
        let b = CGDisplay::main().bounds();
        Ok((b.size.width as u32, b.size.height as u32))
    }

    fn capture(&mut self) -> Result<Frame, String> {
        use std::os::unix::fs::DirBuilderExt;
        let failed =
            |e: &dyn std::fmt::Display| format!("cannot take a picture of the screen: {e}");
        let dir = std::env::temp_dir().join(format!("neo-screen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| failed(&e))?;
        let file = dir.join("screen.png");
        let run = Command::new(SCREENCAPTURE)
            .args(["-x", "-m", "-t", "png"])
            .arg(&file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let png = std::fs::read(&file);
        let _ = std::fs::remove_dir_all(&dir);
        if !run.map_err(|e| failed(&e))?.success() {
            return Err(failed(&"screencapture failed"));
        }
        let img = image::load_from_memory(&png.map_err(|e| failed(&e))?)
            .map_err(|e| failed(&e))?
            .into_rgb8();
        Ok(Frame {
            width: img.width(),
            height: img.height(),
            rgb: img.into_raw(),
        })
    }

    fn pointer(&mut self) -> Result<Point, String> {
        let p = self.at()?;
        Ok(Point {
            x: p.x as i32,
            y: p.y as i32,
        })
    }

    fn move_to(&mut self, p: Point) -> Result<(), String> {
        let (button, _, _, dragged) = button_of(self.held.unwrap_or_default());
        let kind = if self.held.is_some() {
            dragged
        } else {
            CGEventType::MouseMoved
        };
        let to = CGPoint::new(f64::from(p.x), f64::from(p.y));
        CGEvent::new_mouse_event(source()?, kind, to, button)
            .map_err(refused)?
            .post(CGEventTapLocation::HID);
        Ok(())
    }

    fn button(&mut self, b: Button, down: bool, count: u32) -> Result<(), String> {
        let (button, press, release, _) = button_of(b);
        let kind = if down { press } else { release };
        let e = CGEvent::new_mouse_event(source()?, kind, self.at()?, button).map_err(refused)?;
        e.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, i64::from(count));
        e.post(CGEventTapLocation::HID);
        self.held = down.then_some(b);
        Ok(())
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<(), String> {
        // Three lines a notch; positive is up and left here.
        CGEvent::new_scroll_event(source()?, ScrollEventUnit::LINE, 2, -dy * 3, -dx * 3, 0)
            .map_err(refused)?
            .post(CGEventTapLocation::HID);
        Ok(())
    }

    fn press(&mut self, combo: &Combo) -> Result<(), String> {
        let mut flags = CGEventFlags::CGEventFlagNull;
        for m in &combo.modifiers {
            flags |= match m {
                Modifier::Ctrl => CGEventFlags::CGEventFlagControl,
                Modifier::Shift => CGEventFlags::CGEventFlagShift,
                Modifier::Alt => CGEventFlags::CGEventFlagAlternate,
                Modifier::Meta => CGEventFlags::CGEventFlagCommand,
            };
        }
        if let Some(code) = key_code(combo.key) {
            return self.key(code, flags);
        }
        let Key::Char(c) = combo.key else {
            return Err("this key does not exist on a Mac".into());
        };
        if combo.modifiers.is_empty() {
            return self.write(&c.to_string());
        }
        let c = c.to_lowercase().next().unwrap_or(c);
        let code = self
            .keys
            .get(&c)
            .ok_or_else(|| format!("no key gives {c:?} on this keyboard layout"))?;
        self.key(*code, flags)
    }

    fn text(&mut self, text: &str) -> Result<(), String> {
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.key(36, CGEventFlags::CGEventFlagNull)?;
            }
            let clean: Vec<char> = line
                .chars()
                .filter(|c| *c == '\t' || !c.is_control())
                .collect();
            // An event carries about twenty characters.
            for part in clean.chunks(10) {
                self.write(&part.iter().collect::<String>())?;
            }
        }
        Ok(())
    }

    fn windows(&mut self) -> Result<Vec<Window>, String> {
        Ok(layered().into_iter().map(|(_, w)| w).collect())
    }

    fn focused(&mut self) -> Result<Option<Window>, String> {
        // Ordinary windows are on layer 0; the first is the active application's.
        Ok(layered().into_iter().find(|(l, _)| *l == 0).map(|(_, w)| w))
    }

    fn focus(&mut self, id: u64) -> Result<(), String> {
        let app = layered()
            .into_iter()
            .find(|(_, w)| w.id == id)
            .map(|(_, w)| w.app)
            .ok_or("no such window")?;
        let run = Command::new("/usr/bin/open")
            .args(["-a", &app])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        match run {
            Ok(s) if s.success() => Ok(()),
            _ => Err(format!("{app} cannot be brought to the front")),
        }
    }
}
