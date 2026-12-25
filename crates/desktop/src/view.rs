//! What the model sees of a screen, and where the points it answers with are.

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::RgbImage;

use crate::{Point, Window};

/// Longest side of the picture given to a model: above it, the services shrink it themselves and the
/// coordinates they answer with are no longer ours.
pub const VIEW_MAX: u32 = 1440;
/// Tried in turn until the picture is light enough to travel (a photograph full screen).
const QUALITIES: [u8; 3] = [82, 65, 40];
const JPEG_MAX: usize = 340 * 1024;

/// The pixels of a screen, three bytes each.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame({}x{})", self.width, self.height)
    }
}

impl Frame {
    /// Blackens what `hidden` says of the windows, the ones above excepted: only what a person would see of a
    /// hidden window goes. `size` is the screen's, in the units of the windows (front to back).
    pub fn hide(&mut self, size: (u32, u32), windows: &[Window], hidden: impl Fn(&Window) -> bool) {
        if !windows.iter().any(&hidden) || size.0 == 0 || size.1 == 0 {
            return;
        }
        let (sx, sy) = (
            f64::from(self.width) / f64::from(size.0),
            f64::from(self.height) / f64::from(size.1),
        );
        let (w, h) = (self.width as usize, self.height as usize);
        let clamp = |v: f64, max: usize| (v.max(0.0) as usize).min(max);
        // One mark per pixel: whose window it belongs to, the back one first.
        let mut black = vec![false; w * h];
        for win in windows.iter().rev() {
            let hide = hidden(win);
            // A hidden window loses its border pixels too.
            let x0 = clamp((f64::from(win.x) * sx).floor(), w);
            let x1 = clamp((f64::from(win.x + win.w as i32) * sx).ceil(), w);
            let y0 = clamp((f64::from(win.y) * sy).floor(), h);
            let y1 = clamp((f64::from(win.y + win.h as i32) * sy).ceil(), h);
            for row in y0..y1 {
                if x0 < x1 {
                    black[row * w + x0..row * w + x1].fill(hide);
                }
            }
        }
        for (px, b) in self.rgb.chunks_exact_mut(3).zip(black) {
            if b {
                px.fill(0);
            }
        }
    }
}

/// The picture shown to the model, and how to go back to the screen.
#[derive(Debug, Clone)]
pub struct View {
    pub width: u32,
    pub height: u32,
    pub jpeg: Vec<u8>,
    screen: (u32, u32),
}

impl View {
    /// `screen`: the size of the screen in the units of its pointer.
    pub fn new(frame: Frame, screen: (u32, u32)) -> Result<View, String> {
        let bad = || "the picture of the screen is unreadable".to_string();
        if screen.0 == 0 || screen.1 == 0 || frame.width == 0 || frame.height == 0 {
            return Err(bad());
        }
        let (fw, fh) = (frame.width, frame.height);
        let img = RgbImage::from_raw(fw, fh, frame.rgb).ok_or_else(bad)?;
        let long = screen.0.max(screen.1);
        let k = f64::from(VIEW_MAX.min(long)) / f64::from(long);
        let side = |v: u32| ((f64::from(v) * k).round() as u32).max(1);
        let (width, height) = (side(screen.0), side(screen.1));
        let img = if (width, height) == (fw, fh) {
            img
        } else {
            image::imageops::resize(&img, width, height, FilterType::Triangle)
        };
        let mut jpeg = Vec::new();
        for q in QUALITIES {
            jpeg.clear();
            JpegEncoder::new_with_quality(&mut jpeg, q)
                .encode_image(&img)
                .map_err(|_| bad())?;
            if jpeg.len() <= JPEG_MAX {
                break;
            }
        }
        Ok(View {
            width,
            height,
            jpeg,
            screen,
        })
    }

    /// The place on the screen of a point of the picture.
    pub fn on_screen(&self, x: i32, y: i32) -> Result<Point, String> {
        locate((self.width, self.height), self.screen, x, y)
    }

    /// Where a place of the screen is in the picture (outside of it for one that is not shown).
    pub fn in_picture(&self, p: Point) -> (i32, i32) {
        let at = |v: i32, from: u32, to: u32| {
            (f64::from(v) * f64::from(to) / f64::from(from)).floor() as i32
        };
        (
            at(p.x, self.screen.0, self.width),
            at(p.y, self.screen.1, self.height),
        )
    }
}

/// The middle of the pixel `(x, y)` of a picture of size `view`, on a screen of size `screen`.
fn locate(view: (u32, u32), screen: (u32, u32), x: i32, y: i32) -> Result<Point, String> {
    let inside = |v: i32, max: u32| u32::try_from(v).is_ok_and(|v| v < max);
    if !inside(x, view.0) || !inside(y, view.1) {
        return Err(format!(
            "({x}, {y}) is outside the picture, which is {} by {}",
            view.0, view.1
        ));
    }
    let at = |v: i32, from: u32, to: u32| {
        ((f64::from(v) + 0.5) * f64::from(to) / f64::from(from)) as i32
    };
    Ok(Point {
        x: at(x, view.0, screen.0),
        y: at(y, view.1, screen.1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: u32, h: u32) -> Frame {
        Frame {
            width: w,
            height: h,
            rgb: vec![200; (w * h * 3) as usize],
        }
    }

    #[test]
    fn a_large_screen_is_shrunk_and_its_points_come_back() {
        // A Retina screen: 2880 x 1800 pixels for 1440 x 900 points.
        let v = View::new(frame(2880, 1800), (1440, 900)).unwrap();
        assert_eq!((v.width, v.height), (1440, 900));
        assert_eq!(v.on_screen(100, 200).unwrap(), Point { x: 100, y: 200 });
        // A 4K screen.
        let v = View::new(frame(3840, 2160), (3840, 2160)).unwrap();
        assert_eq!((v.width, v.height), (1440, 810));
        assert_eq!(v.on_screen(720, 405).unwrap(), Point { x: 1921, y: 1081 });
        assert_eq!(v.on_screen(1439, 809).unwrap(), Point { x: 3838, y: 2158 });
        for (x, y) in [(-1, 0), (1440, 0), (0, 810)] {
            assert!(v.on_screen(x, y).unwrap_err().contains("1440 by 810"));
        }
        assert_eq!(&v.jpeg[..2], [0xFF, 0xD8]);
        assert!(View::new(frame(0, 0), (0, 0)).is_err());
    }

    #[test]
    fn a_hidden_window_is_black_except_under_another() {
        let win = |id, app: &str, x, y, w, h| Window {
            id,
            app: app.into(),
            title: String::new(),
            x,
            y,
            w,
            h,
        };
        // Front to back: a visible window over the corner of a hidden one, partly off the screen.
        let windows = [win(1, "notes", 0, 0, 4, 4), win(2, "vault", 2, 2, 20, 4)];
        let mut f = frame(10, 10);
        f.hide((10, 10), &windows, |w| w.app == "vault");
        let px = |x: usize, y: usize| f.rgb[(y * 10 + x) * 3];
        assert_eq!(px(3, 3), 200, "above");
        assert_eq!(px(5, 3), 0);
        assert_eq!(px(9, 5), 0);
        assert_eq!(px(2, 5), 0);
        assert_eq!(px(9, 6), 200, "beside");
        // Twice as many pixels as points.
        let mut f = frame(20, 20);
        f.hide((10, 10), &windows, |w| w.app == "vault");
        assert_eq!(f.rgb[(8 * 20 + 9) * 3], 0);
        assert_eq!(f.rgb[(7 * 20 + 7) * 3], 200);
    }
}
