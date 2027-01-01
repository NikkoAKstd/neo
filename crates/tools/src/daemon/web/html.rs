//! Minimal HTML to text conversion: drops scripts, styles and comments, turns
//! block elements into line breaks, decodes the common entities.

const SKIPPED: [&str; 5] = ["script", "style", "noscript", "template", "svg"];
const BLOCKS: [&str; 26] = [
    "p",
    "div",
    "br",
    "hr",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "li",
    "tr",
    "table",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "nav",
    "pre",
    "blockquote",
    "title",
    "dl",
    "dt",
];

pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        push_text(&mut out, &rest[..lt]);
        rest = &rest[lt..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.find("-->").map_or("", |i| &after[i + 3..]);
            continue;
        }
        let Some(gt) = rest.find('>') else {
            // Unterminated tag: nothing renderable follows.
            rest = "";
            break;
        };
        let inner = &rest[1..gt];
        rest = &rest[gt + 1..];
        let closing = inner.starts_with('/');
        let name: String = inner
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        if name.is_empty() {
            continue; // `<!doctype>`, `<?xml ?>`, a stray `<`
        }
        if !closing && SKIPPED.contains(&name.as_str()) && !inner.ends_with('/') {
            // Case-insensitive search that never copies the remainder.
            rest = match find_close(rest.as_bytes(), name.as_bytes()) {
                Some(i) => {
                    let tail = &rest[i..];
                    tail.find('>').map_or("", |g| &tail[g + 1..])
                }
                None => "",
            };
        } else if BLOCKS.contains(&name.as_str()) {
            out.push('\n');
            if name == "li" && !closing {
                out.push_str("- ");
            }
        }
    }
    push_text(&mut out, rest);
    tidy(&out)
}

/// Offset of the first `</name` (ASCII case-insensitive) in `hay`.
fn find_close(hay: &[u8], name: &[u8]) -> Option<usize> {
    let n = name.len() + 2;
    hay.windows(n)
        .position(|w| w[0] == b'<' && w[1] == b'/' && w[2..].eq_ignore_ascii_case(name))
}

/// Appends text with entities decoded and whitespace runs collapsed.
fn push_text(out: &mut String, text: &str) {
    let decoded = decode_entities(text);
    for c in decoded.chars() {
        if c.is_whitespace() {
            if !out.ends_with([' ', '\n']) {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        // Only the next few bytes can hold an entity name: never scan further.
        let decoded = rest.as_bytes()[1..]
            .iter()
            .take(11)
            .position(|&b| b == b';')
            .and_then(|e| entity(&rest[1..1 + e]).map(|c| (c, e + 2)));
        match decoded {
            Some((c, used)) => {
                out.push(c);
                rest = &rest[used..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => {
            let n = name.strip_prefix('#')?;
            let code = match n.strip_prefix(['x', 'X']) {
                Some(h) => u32::from_str_radix(h, 16).ok()?,
                None => n.parse().ok()?,
            };
            char::from_u32(code).filter(|c| *c != '\0')
        }
    }
}

/// Trims each line and keeps at most one blank line in a row.
fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = true;
    for line in s.split('\n') {
        let line = line.trim();
        if line.is_empty() {
            if !blank {
                out.push('\n');
            }
            blank = true;
        } else {
            out.push_str(line);
            out.push('\n');
            blank = false;
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Best of five runs, in seconds: on a host busy with other tests, two can both be disturbed.
    fn time(body: &str) -> f64 {
        (0..5)
            .map(|_| {
                let t = Instant::now();
                let _ = html_to_text(body);
                t.elapsed().as_secs_f64()
            })
            .fold(f64::MAX, f64::min)
    }

    /// Linear means 4x the input costs about 4x the time; quadratic costs
    /// 16x. The bound (8x, with a floor against timer noise) is on the ratio,
    /// not on the wall clock, so a slow host does not make it flaky.
    fn linear(unit: &str) {
        let small = unit.repeat(512 * 1024 / unit.len());
        let large = unit.repeat(2 * 1024 * 1024 / unit.len());
        let (ts, tl) = (time(&small), time(&large));
        assert!(
            tl < 8.0 * ts.max(0.02) && tl < 10.0,
            "{unit:?}: {ts:.3}s for 512 KiB, {tl:.3}s for 2 MiB"
        );
    }

    #[test]
    fn repeated_empty_scripts_are_linear() {
        linear("<script></script>");
        linear("<STYLE></STYLE>");
    }

    #[test]
    fn other_pathological_shapes_are_linear() {
        for unit in ["<script>", "<p", "<!--", "&", "<div>"] {
            linear(unit);
        }
    }

    #[test]
    fn skipped_blocks_are_still_skipped() {
        assert_eq!(html_to_text("a<SCRIPT>x</ScRiPt>b<style>y</style>c"), "abc");
    }
}
