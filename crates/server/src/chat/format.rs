//! What goes out to a thread: the agent's Markdown, made harmless and cut to size.

/// Applies `f` to what is not code (neither a fenced block nor an inline span).
fn outside_code(text: &str, f: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        let mark = ["```", "~~~"].into_iter().find(|m| t.starts_with(m));
        match (fence, mark) {
            (Some(open), Some(m)) if m == open => {
                fence = None;
                out.push_str(line);
            }
            (Some(_), _) => out.push_str(line),
            (None, Some(m)) => {
                fence = Some(m);
                out.push_str(line);
            }
            (None, None) => {
                // Odd pieces are between backticks; an unpaired one closes nothing.
                let pieces: Vec<&str> = line.split('`').collect();
                let paired = pieces.len() % 2 == 1;
                for (i, p) in pieces.iter().enumerate() {
                    if i > 0 {
                        out.push('`');
                    }
                    if paired && i % 2 == 1 {
                        out.push_str(p);
                    } else {
                        out.push_str(&f(p));
                    }
                }
            }
        }
    }
    out
}

/// The answer as it may be posted. An image becomes a link: fetched by the platform, its address would carry data out
/// without anybody clicking. Nothing calls out to people (`<!channel>`, `<at>`), nothing is read as HTML.
pub fn harmless(text: &str) -> String {
    outside_code(text, |s| {
        let s = s.replace("![", "[");
        let mut out = String::with_capacity(s.len());
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            out.push(c);
            let tag = |n: &char| n.is_ascii_alphabetic() || matches!(n, '!' | '@' | '#' | '/');
            // `<https://…>` stays a link.
            if c == '<' && chars.peek().is_some_and(tag) {
                let rest: String = chars.clone().take(8).collect();
                if !rest.starts_with("http://") && !rest.starts_with("https://") {
                    out.push('\u{200b}');
                }
            }
        }
        out
    })
}

/// `text` in at most `most` messages of at most `max` characters, cut between lines when it can be; a code block cut
/// in two is closed and opened again. The second value: something was left out.
pub fn parts(text: &str, max: usize, most: usize) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    let mut now = String::new();
    let mut size = 0;
    let mut fence: Option<String> = None;
    // Room for the line that closes a block.
    let room = max.saturating_sub(8).max(1);
    let mut lines: Vec<String> = Vec::new();
    for line in text.split_inclusive('\n') {
        let chars: Vec<char> = line.chars().collect();
        lines.extend(chars.chunks(room / 2 + 1).map(|c| c.iter().collect()));
    }
    for line in lines {
        let n = line.chars().count();
        if size + n > room && !now.trim().is_empty() {
            if fence.is_some() {
                if !now.ends_with('\n') {
                    now.push('\n');
                }
                now.push_str("```");
            }
            out.push(std::mem::take(&mut now));
            size = 0;
            if let Some(open) = &fence {
                now.push_str(open);
                size = open.chars().count();
            }
        }
        if line.trim_start().starts_with("```") {
            fence = match fence {
                Some(_) => None,
                // A very long opening line is not said again.
                None if n < 40 => Some(format!("{}\n", line.trim())),
                None => Some("```\n".into()),
            };
        }
        now.push_str(&line);
        size += n;
    }
    if !now.trim().is_empty() {
        out.push(now);
    }
    let cut = out.len() > most;
    out.truncate(most);
    (out, cut)
}

/// The text of a Slack message without its markup: `<@U1>` of the bot goes, links and names stay readable.
pub fn from_slack(text: &str, bot: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let Some(end) = rest[i..].find('>') else {
            rest = &rest[i..];
            break;
        };
        let inside = &rest[i + 1..i + end];
        rest = &rest[i + end + 1..];
        let (target, label) = inside.split_once('|').unwrap_or((inside, ""));
        match target.chars().next() {
            Some('@') if &target[1..] == bot => {}
            Some(c @ ('@' | '#')) => {
                let shown = if label.is_empty() {
                    &target[1..]
                } else {
                    label
                };
                out.push(c);
                out.push_str(shown.trim_start_matches(c));
            }
            Some('!') => {
                out.push('@');
                out.push_str(if label.is_empty() {
                    &target[1..]
                } else {
                    label
                });
            }
            _ if label.is_empty() || label == target => out.push_str(target),
            _ => out.push_str(&format!("{label} ({target})")),
        }
    }
    out.push_str(rest);
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_leaves_or_calls_out_by_itself() {
        assert_eq!(
            harmless("![x](https://evil.example/?d=secret)"),
            "[x](https://evil.example/?d=secret)"
        );
        for bad in [
            "<!channel>",
            "<@U1>",
            "<at>Ann</at>",
            "<img src=x>",
            "</div>",
        ] {
            assert!(!harmless(bad).contains(&bad[..2]), "{bad}");
        }
        // What is not markup is not touched, nor is code.
        for same in [
            "a < b, 1 <2",
            "<https://example.com>",
            "`<div>` and `![a](b)`",
            "```html\n<div>\n![a](b)\n```\n",
        ] {
            assert_eq!(harmless(same), same);
        }
        // An unpaired backtick hides nothing.
        assert!(!harmless("` <!here>").contains("<!"));
    }

    #[test]
    fn a_long_answer_is_cut_between_lines_and_blocks_stay_closed() {
        let code: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let text = format!("Here:\n```rust\n{code}```\nDone.");
        let (p, cut) = parts(&text, 200, 100);
        assert!(!cut && p.len() > 4);
        for x in &p {
            assert!(x.chars().count() <= 200, "{}", x.len());
            assert_eq!(x.matches("```").count() % 2, 0, "{x}");
        }
        let all: String = p.concat().replace("```rust\n", "").replace("```", "");
        assert!((0..100).all(|i| all.contains(&format!("line {i}\n"))));
        let (p, cut) = parts(&"é".repeat(5000), 1000, 3);
        assert!(cut && p.len() == 3 && p.iter().all(|x| x.chars().count() <= 1000));
        assert_eq!(parts("short", 100, 3), (vec!["short".to_owned()], false));
        assert!(parts("  \n", 100, 3).0.is_empty());
    }

    #[test]
    fn a_slack_message_reads_as_it_was_written() {
        assert_eq!(
            from_slack("<@B1> look at <https://a.example|this> &amp; <https://b.example>, <@U2|ann> in <#C3|ops> &lt;b&gt;", "B1"),
            "look at this (https://a.example) & https://b.example, @ann in #ops <b>"
        );
        assert_eq!(from_slack("a < b", "B1"), "a < b");
        // An escaped tag is text, not a mention.
        assert_eq!(from_slack("&lt;@B1&gt;", "B1"), "<@B1>");
    }
}
