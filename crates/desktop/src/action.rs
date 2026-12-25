//! What a model may do on a screen.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{Button, Combo, Point, Screen, View};

/// Characters typed by one action.
pub const TEXT_MAX: usize = 5000;
const NOTCHES_MAX: u32 = 30;
/// A drag goes through this many points: programs ignore one that jumps.
const DRAG_STEPS: i32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

/// Coordinates are those of the last [`View`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Click {
        x: i32,
        y: i32,
        #[serde(default)]
        button: Button,
        /// 2 for a double click.
        #[serde(default = "one")]
        count: u32,
    },
    Move {
        x: i32,
        y: i32,
    },
    Drag {
        x: i32,
        y: i32,
        to_x: i32,
        to_y: i32,
    },
    Scroll {
        x: i32,
        y: i32,
        direction: Direction,
        #[serde(default = "three")]
        amount: u32,
    },
    Type {
        text: String,
    },
    Key {
        keys: String,
    },
}

fn one() -> u32 {
    1
}

fn three() -> u32 {
    3
}

impl Action {
    /// The points it touches, in the coordinates of the view.
    pub fn points(&self) -> Vec<(i32, i32)> {
        match *self {
            Action::Click { x, y, .. } | Action::Move { x, y } | Action::Scroll { x, y, .. } => {
                vec![(x, y)]
            }
            Action::Drag { x, y, to_x, to_y } => vec![(x, y), (to_x, to_y)],
            Action::Type { .. } | Action::Key { .. } => Vec::new(),
        }
    }

    /// Everything that can be refused before the screen is touched.
    pub fn check(&self) -> Result<(), String> {
        match self {
            Action::Click { count, .. } if !(1..=3).contains(count) => {
                Err("`count` is 1, 2 or 3".into())
            }
            Action::Type { text } if text.chars().count() > TEXT_MAX => {
                Err(format!("at most {TEXT_MAX} characters at once"))
            }
            Action::Type { text } if text.is_empty() => Err("`text` is empty".into()),
            Action::Key { keys } => Combo::parse(keys).map(|_| ()),
            _ => Ok(()),
        }
    }
}

fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Does `action` on `screen`, as seen in `view`. Blocks for a moment: not for an async thread.
pub fn act(screen: &mut dyn Screen, view: &View, action: &Action) -> Result<(), String> {
    action.check()?;
    let points = action
        .points()
        .into_iter()
        .map(|(x, y)| view.on_screen(x, y))
        .collect::<Result<Vec<Point>, String>>()?;
    if let Some(p) = points.first() {
        screen.move_to(*p)?;
        pause(40);
    }
    match action {
        Action::Move { .. } => Ok(()),
        Action::Click { button, count, .. } => {
            for n in 1..=*count {
                screen.button(*button, true, n)?;
                pause(20);
                screen.button(*button, false, n)?;
                pause(40);
            }
            Ok(())
        }
        Action::Drag { .. } => {
            let (from, to) = (points[0], points[1]);
            screen.button(Button::Left, true, 1)?;
            let mut moved = Ok(());
            for i in 1..=DRAG_STEPS {
                pause(15);
                moved = screen.move_to(Point {
                    x: from.x + (to.x - from.x) * i / DRAG_STEPS,
                    y: from.y + (to.y - from.y) * i / DRAG_STEPS,
                });
                if moved.is_err() {
                    break;
                }
            }
            pause(60);
            // Whatever happened, the button never stays down.
            screen.button(Button::Left, false, 1)?;
            moved
        }
        Action::Scroll {
            direction, amount, ..
        } => {
            let n = (*amount).clamp(1, NOTCHES_MAX) as i32;
            let (dx, dy) = match direction {
                Direction::Up => (0, -n),
                Direction::Down => (0, n),
                Direction::Left => (-n, 0),
                Direction::Right => (n, 0),
            };
            screen.scroll(dx, dy)
        }
        Action::Type { text } => screen.text(text),
        Action::Key { keys } => screen.press(&Combo::parse(keys)?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Frame, Window};

    /// Writes down what is asked of it.
    #[derive(Default)]
    struct Paper(Vec<String>, bool);

    impl Screen for Paper {
        fn size(&mut self) -> Result<(u32, u32), String> {
            Ok((200, 100))
        }
        fn capture(&mut self) -> Result<Frame, String> {
            Err("none".into())
        }
        fn pointer(&mut self) -> Result<Point, String> {
            Ok(Point::default())
        }
        fn move_to(&mut self, p: Point) -> Result<(), String> {
            if self.1 && self.0.len() > 2 {
                return Err("lost".into());
            }
            self.0.push(format!("to {},{}", p.x, p.y));
            Ok(())
        }
        fn button(&mut self, b: Button, down: bool, count: u32) -> Result<(), String> {
            let way = if down { "down" } else { "up" };
            self.0.push(format!("{b:?} {way} {count}"));
            Ok(())
        }
        fn scroll(&mut self, dx: i32, dy: i32) -> Result<(), String> {
            self.0.push(format!("wheel {dx},{dy}"));
            Ok(())
        }
        fn press(&mut self, c: &Combo) -> Result<(), String> {
            self.0.push(format!("{c:?}"));
            Ok(())
        }
        fn text(&mut self, t: &str) -> Result<(), String> {
            self.0.push(format!("text {t}"));
            Ok(())
        }
        fn windows(&mut self) -> Result<Vec<Window>, String> {
            Ok(Vec::new())
        }
        fn focused(&mut self) -> Result<Option<Window>, String> {
            Ok(None)
        }
        fn focus(&mut self, _: u64) -> Result<(), String> {
            Ok(())
        }
    }

    fn view() -> View {
        let rgb = vec![0; 200 * 100 * 3];
        let f = Frame {
            width: 200,
            height: 100,
            rgb,
        };
        View::new(f, (200, 100)).unwrap()
    }

    fn done(json: &str) -> Result<Vec<String>, String> {
        let a: Action = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let mut p = Paper::default();
        act(&mut p, &view(), &a).map(|()| p.0)
    }

    #[test]
    fn actions_do_what_they_say() {
        assert_eq!(
            done(r#"{"action":"click","x":10,"y":20}"#).unwrap(),
            ["to 10,20", "Left down 1", "Left up 1"]
        );
        let double = done(r#"{"action":"click","x":1,"y":2,"count":2,"button":"right"}"#).unwrap();
        assert_eq!(double[3..], ["Right down 2", "Right up 2"]);
        assert_eq!(
            done(r#"{"action":"scroll","x":5,"y":5,"direction":"up","amount":900}"#).unwrap()[1],
            "wheel 0,-30"
        );
        let drag = done(r#"{"action":"drag","x":0,"y":0,"to_x":120,"to_y":60}"#).unwrap();
        assert_eq!(drag[drag.len() - 2..], ["to 120,60", "Left up 1"]);
        assert_eq!(done(r#"{"action":"type","text":"é"}"#).unwrap(), ["text é"]);
    }

    #[test]
    fn what_cannot_be_done_touches_nothing() {
        for bad in [
            r#"{"action":"click","x":200,"y":20}"#,
            r#"{"action":"click","x":1,"y":2,"count":9}"#,
            r#"{"action":"key","keys":"nope"}"#,
            r#"{"action":"type","text":""}"#,
            r#"{"action":"run","command":"ls"}"#,
        ] {
            assert!(done(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_drag_that_fails_releases_the_button() {
        let mut p = Paper(Vec::new(), true);
        let a = Action::Drag {
            x: 0,
            y: 0,
            to_x: 90,
            to_y: 90,
        };
        assert!(act(&mut p, &view(), &a).is_err());
        assert_eq!(p.0.last().unwrap(), "Left up 1");
    }
}
