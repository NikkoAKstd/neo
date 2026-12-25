//! The animations of the terminal: the « Pixels » scene of the effort selector, and the rain of signs of
//! the fan-out mode. The same drawings as the WebUI (`web/src/lib/effortFx.ts`, `fanOut.ts`), in its
//! default colours, reduced to what a terminal can show: half a character per pixel with 24-bit or 256
//! colours, shaded blocks with 16. Without colours there is no animation at all (see `dial`).
//!
//! Pure: a time gives an image, as styled lines.

use crate::ui::{Depth, Style};

pub type Rgb = [f32; 3];

/// The colours of « Pixels »: low bars, high bars, comets.
const PIXELS: [Rgb; 3] = [
    [44.0, 96.0, 70.0],
    [61.0, 176.0, 112.0],
    [178.0, 232.0, 198.0],
];
/// The rain: its thread, its glow, the head of a column.
const RAIN: [Rgb; 3] = [
    [31.0, 92.0, 58.0],
    [61.0, 190.0, 118.0],
    [184.0, 238.0, 204.0],
];
/// The rain on a light background.
const RAIN_LIGHT: [Rgb; 3] = [
    [150.0, 200.0, 172.0],
    [44.0, 146.0, 92.0],
    [11.0, 94.0, 52.0],
];

fn mix(a: Rgb, b: Rgb, k: f32) -> Rgb {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * k)
}

/// A number between 0 and 1, always the same for the same pair.
fn rnd(i: i32, k: i32) -> f32 {
    let n = i
        .wrapping_mul(374_761_393)
        .wrapping_add(k.wrapping_mul(668_265_263));
    let n = (n ^ ((n as u32) >> 13) as i32).wrapping_mul(1_274_126_177);
    ((n ^ ((n as u32) >> 16) as i32) as u32) as f32 / 4_294_967_296.0
}

/// Smooth noise between 0 and 1.
fn noise(x: f32, y: f32) -> f32 {
    let (xi, yi) = (x.floor() as i32, y.floor() as i32);
    let ease = |f: f32| f * f * (3.0 - 2.0 * f);
    let (u, v) = (ease(x - x.floor()), ease(y - y.floor()));
    let row = |y: i32| rnd(xi, y) * (1.0 - u) + rnd(xi + 1, y) * u;
    row(yi) * (1.0 - v) + row(yi + 1) * v
}

/// The terminal says it has a light background (`COLORFGBG`, set by some); dark otherwise.
pub fn light_background() -> bool {
    std::env::var("COLORFGBG")
        .ok()
        .and_then(|v| v.rsplit(';').next()?.parse::<u8>().ok())
        .is_some_and(|bg| bg == 7 || bg == 15)
}

/// The SGR code of a colour, in the foreground or (`bg`) the background.
fn code(st: Style, c: Rgb, bg: bool) -> String {
    let [r, g, b] = c.map(|v| v.clamp(0.0, 255.0).round() as u8);
    match st.depth {
        Depth::True => format!("{};2;{r};{g};{b}", if bg { 48 } else { 38 }),
        Depth::Ansi256 => {
            let i = crate::ui::to_ansi256(r, g, b);
            format!("{};5;{i}", if bg { 48 } else { 38 })
        }
        Depth::Ansi16 => {
            // The nearest of the names a terminal always has; its own theme sets the real colours.
            const NAMES: [(u8, Rgb); 6] = [
                (90, [70.0, 75.0, 90.0]),
                (34, [80.0, 100.0, 180.0]),
                (36, [70.0, 140.0, 160.0]),
                (32, [70.0, 165.0, 125.0]),
                (33, [210.0, 170.0, 80.0]),
                (92, [165.0, 220.0, 190.0]),
            ];
            let far = |o: &Rgb| (0..3).map(|i| (o[i] - c[i]).powi(2)).sum::<f32>();
            let near = NAMES
                .iter()
                .min_by(|a, b| far(&a.1).total_cmp(&far(&b.1)))
                .map_or(37, |n| n.0);
            (if bg { near + 10 } else { near }).to_string()
        }
    }
}

/// One character on screen, with its colours.
type Cell = (char, Option<Rgb>, Option<Rgb>);

/// A line of cells; neighbours of the same colours share one code.
fn paint(st: Style, cells: &[Cell]) -> String {
    let mut out = String::new();
    let mut now = String::new();
    for (ch, fg, bg) in cells {
        let mut sgr = Vec::new();
        if st.color {
            sgr.extend(fg.map(|c| code(st, c, false)));
            sgr.extend(bg.map(|c| code(st, c, true)));
        }
        let sgr = sgr.join(";");
        if sgr != now {
            if !now.is_empty() {
                out.push_str("\x1b[0m");
            }
            if !sgr.is_empty() {
                out.push_str(&format!("\x1b[{sgr}m"));
            }
            now = sgr;
        }
        out.push(*ch);
    }
    if !now.is_empty() {
        out.push_str("\x1b[0m");
    }
    out
}

/// What there is to see of a LED: its colour and how lit it is (0 to 1).
fn led(q: i32, r: i32, rows: i32, t: f32, power: f32) -> (Rgb, f32) {
    let height = |n: i32, up: i32| -> f32 {
        if n.rem_euclid(3) == 2 {
            return 0.0;
        }
        let wave = noise(n.div_euclid(3) as f32 * 0.55, t * 0.45);
        (1.0 + wave * rows as f32 * (0.35 + power * 0.6) - up as f32 - 1.0).clamp(0.0, 1.0)
    };
    // The background, an equalizer that slides slowly.
    let slide = q as f32 - t * 3.6;
    let n = slide.floor() as i32;
    let part = slide - slide.floor();
    let up = rows - 1 - r;
    let back = (height(n, up) * (1.0 - part) + height(n + 1, up) * part) * 0.6;
    let mut color = mix(PIXELS[0], PIXELS[1], up as f32 / rows as f32);
    let mut lit = back;
    // In front, one comet per row, on some of them: with four rows of LEDs, on one at the lowest level,
    // three in the middle, all at the highest.
    let r = r + 7;
    if rnd(r, 41) < 0.3 + power * 0.55 {
        const LAP: f32 = 30.0;
        let near = rnd(r, 42) > 0.55;
        let tail = 3.0 + power * 11.0;
        let speed = if near { 18.0 } else { 9.6 };
        let behind = (rnd(r, 43) * LAP + t * speed - q as f32).rem_euclid(LAP);
        let on = if behind < tail {
            (1.0 - behind / tail).powf(1.4)
        } else {
            (behind - LAP + 1.0).clamp(0.0, 1.0)
        } * 0.95;
        color = mix(color, PIXELS[if near { 2 } else { 1 }], on);
        lit = lit + (1.0 - lit) * on;
    }
    (color, lit)
}

/// How lit the LEDs of the chosen level stay when nothing passes: the panel shows how far it goes.
const REST: f32 = 0.16;

/// The « Pixels » panel on `width` × `rows` characters, lit on its first `fill` columns; the others show
/// LEDs that are off. `t`: the time of the scene; `power` (0 to 1): how lively it is.
pub fn pixels(
    st: Style,
    width: usize,
    rows: usize,
    fill: usize,
    t: f32,
    power: f32,
) -> Vec<String> {
    let base: Rgb = if light_background() {
        [236.0; 3]
    } else {
        [28.0, 30.0, 38.0]
    };
    let halves = st.depth != Depth::Ansi16;
    let high = (rows * 2) as i32;
    let off: Cell = ('·', Some(mix(base, [128.0; 3], 0.45)), None);
    (0..rows)
        .map(|row| {
            let cells: Vec<Cell> = (0..width)
                .map(|x| {
                    if x >= fill {
                        return off;
                    }
                    let at = |half: usize| led(x as i32, (row * 2 + half) as i32, high, t, power);
                    let (top, low) = (at(0), at(1));
                    if !halves {
                        // Sixteen colours: the shade of the block says how lit it is.
                        let (color, lit) = if top.1 > low.1 { top } else { low };
                        let mean = (top.1 + low.1) / 2.0;
                        return match (mean * 4.6) as usize {
                            0 | 1 => ('░', Some(color), None),
                            2 => ('▒', Some(color), None),
                            _ if lit < 0.95 => ('▓', Some(color), None),
                            _ => ('█', Some(color), None),
                        };
                    }
                    let shade = |(c, lit): (Rgb, f32)| Some(mix(base, c, lit.max(REST)));
                    ('▀', shade(top), shade(low))
                })
                .collect();
            paint(st, &cells)
        })
        .collect()
}

/// The signs of the rain: one column wide in every font.
const SIGNS: &[u8] = b"0123456789ABCDEFXYZ:.=*+<>|/$#%&";

/// The sign number `n` of the alphabet.
pub fn sign(n: usize) -> char {
    SIGNS[n % SIGNS.len()] as char
}

fn rain_colors() -> [Rgb; 3] {
    if light_background() {
        RAIN_LIGHT
    } else {
        RAIN
    }
}

/// The rain on `width` × `rows` characters. `sweep` (0 to 1): a single shower that crosses the panel from
/// the left and dies out.
pub fn rain(st: Style, width: usize, rows: usize, t: f32, sweep: f32) -> Vec<String> {
    let [far, mid, head] = rain_colors();
    let front = sweep * 1.7 * width as f32;
    let fade = ((1.0 - sweep) * 2.5).clamp(0.0, 1.0);
    (0..rows)
        .map(|r| {
            let cells: Vec<Cell> = (0..width)
                .map(|x| {
                    let i = x as i32;
                    let tail = 3.0 + rnd(i, 21) * 5.0;
                    let lap = rows as f32 + tail + rnd(i, 22) * 4.0;
                    let speed = 5.0 + rnd(i, 23) * 6.0;
                    let behind = (t * speed + rnd(i, 24) * lap).rem_euclid(lap) - r as f32;
                    let seen = ((front - x as f32) / 6.0).clamp(0.0, 1.0)
                        * (1.4 - (front - x as f32) / width as f32).clamp(0.0, 1.0)
                        * fade;
                    if rnd(i, 20) > 0.8 || behind < 0.0 || behind > tail || seen < 0.15 {
                        return (' ', None, None);
                    }
                    let on = (1.0 - behind / tail) * seen;
                    let color = if behind < 1.0 && seen > 0.6 {
                        head
                    } else {
                        mix(far, mid, on)
                    };
                    let swap = (t * 0.7 + rnd(i * 31 + r as i32, 27)) as usize;
                    let n = (rnd(i * 31 + r as i32, 26) * 90.0) as usize + swap;
                    (sign(n), Some(color), None)
                })
                .collect();
            paint(st, &cells)
        })
        .collect()
}

/// How an agent of a fan-out run is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    Queued,
    Running,
    Done,
    Missed,
}

/// A phase of a run, one sign per agent: changing while it works, still and lit once done, a cross when it
/// failed, a dot when it waits. `width` characters per line.
pub fn agents(st: Style, agents: &[Agent], seed: usize, t: f32, width: usize) -> Vec<String> {
    let [_, mid, head] = rain_colors();
    let cells: Vec<Cell> = agents
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let id = (seed * 997 + i) as i32;
            let own = (rnd(id, 30) * 90.0) as usize;
            match a {
                Agent::Queued => (if st.ascii { '.' } else { '·' }, Some([120.0; 3]), None),
                Agent::Running => {
                    let glow = ((t * 0.9 + rnd(id, 32)).fract() * 2.0 - 1.0).abs();
                    let n = own + (t * 2.5 + rnd(id, 31)) as usize;
                    (sign(n), Some(mix(mid, head, glow)), None)
                }
                Agent::Done => (if st.ascii { '#' } else { '■' }, Some(mid), None),
                Agent::Missed => (
                    if st.ascii { 'x' } else { '✗' },
                    Some([214.0, 96.0, 84.0]),
                    None,
                ),
            }
        })
        .collect();
    cells
        .chunks(width.max(1))
        .map(|line| paint(st, line))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::visible_len;

    fn style(depth: Depth) -> Style {
        Style {
            color: true,
            depth,
            ascii: false,
        }
    }

    /// How many LEDs belong to the level.
    fn lit(lines: &[String]) -> usize {
        lines
            .iter()
            .flat_map(|l| l.chars())
            .filter(|c| "▀▄█▓▒░".contains(*c))
            .count()
    }

    #[test]
    fn every_line_keeps_its_width_at_every_depth() {
        for depth in [Depth::Ansi16, Depth::Ansi256, Depth::True] {
            let st = style(depth);
            for t in [0.0, 1.3, 77.7] {
                for l in pixels(st, 40, 4, 20, t, 0.6)
                    .iter()
                    .chain(&rain(st, 40, 4, t, 0.5))
                {
                    assert_eq!(visible_len(l), 40, "{l:?}");
                }
            }
        }
    }

    #[test]
    fn the_panel_is_lit_up_to_the_level_and_livelier_with_it() {
        let st = style(Depth::True);
        let sum = |power: f32| -> f32 {
            (0..400)
                .map(|i| led(i % 20, i % 8, 8, i as f32, power).1)
                .sum()
        };
        assert!(sum(1.0) > sum(0.0));
        assert_eq!(lit(&pixels(st, 40, 4, 10, 5.0, 1.0)), 40);
        assert_eq!(lit(&pixels(st, 40, 4, 0, 5.0, 1.0)), 0);
        assert_ne!(
            pixels(st, 40, 4, 40, 1.0, 0.5),
            pixels(st, 40, 4, 40, 1.5, 0.5)
        );
    }

    #[test]
    fn the_shower_starts_and_ends_empty() {
        let st = style(Depth::Ansi256);
        let empty = |sweep: f32| {
            rain(st, 30, 4, 3.0, sweep)
                .iter()
                .all(|l| l.trim().is_empty())
        };
        assert!(empty(0.0) && empty(1.0) && !empty(0.4));
    }

    #[test]
    fn one_sign_per_agent_even_without_colours() {
        let st = Style {
            color: false,
            depth: Depth::Ansi16,
            ascii: true,
        };
        let all = [
            Agent::Done,
            Agent::Missed,
            Agent::Queued,
            Agent::Done,
            Agent::Done,
        ];
        assert_eq!(agents(st, &all, 0, 1.0, 3), ["#x.", "##"]);
        assert_eq!(
            visible_len(&agents(style(Depth::True), &[Agent::Running; 7], 1, 2.0, 80)[0]),
            7
        );
    }
}
