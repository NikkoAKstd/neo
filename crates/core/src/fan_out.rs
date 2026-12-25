//! The fan-out: a session (or a single message) where the agent may spread a job over many sub-agents at
//! once with the tool [`TOOL`], and gets only their final report back.
//!
//! Outside of it the tool is neither offered to the model nor run: launching dozens of agents is a
//! spending choice, which always comes from the person (the session's switch, or « mode Matrix » written
//! in their message, see [`mentioned`]), never from a text read along the way.

/// The name people see and type. To rename the feature, change this line and `FAN_NAME` in
/// `web/src/lib/fanOut.ts` (a test checks they agree): the note to the model, the keyword, the command of
/// the CLI and the labels of the WebUI all follow. Every identifier (tool, config key, table, methods)
/// says `fan_out` and never changes.
pub const NAME: &str = "Matrix";

/// The tool that spreads the work (see `neo_server::fan_out`).
pub const TOOL: &str = "fan_out";

/// Lower case without the accents of French, composed or not.
fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(|c| match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

/// [`NAME`] as a command: lower case, no accent.
pub fn keyword() -> String {
    fold(NAME)
}

/// Does the message ask for the mode: [`NAME`] right after or right before the word « mode » (accents
/// and case do not matter)? The name alone may be an ordinary word of the person's work.
pub fn mentioned(text: &str) -> bool {
    let name = keyword();
    let text = fold(text);
    let words: Vec<&str> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    words
        .windows(2)
        .any(|w| (w[0] == name && w[1] == "mode") || (w[0] == "mode" && w[1] == name))
}

/// What the model reads when it calls the tool outside of the mode.
pub fn refusal() -> String {
    format!(
        "error: `{TOOL}` is only available when the user turned {NAME} mode on for this \
         session, or wrote \"{NAME} mode\" in their message. Use `delegate_task` or do the work \
         yourself."
    )
}

/// The note added to the requests of a turn that may fan out (never stored).
pub fn note() -> String {
    format!(
        "[{NAME} mode is ON: the user wants you to spread work over many subagents with `{TOOL}`.\n\
         Use it when the same step applies to many items (files, modules, URLs, questions), or when \
         independent agents should check each other's findings. First find the list of items \
         yourself (list files, search), then make ONE `{TOOL}` call: a phase with `items` runs one \
         agent per item; a later phase with `items_from` runs one agent per result of an earlier \
         phase (to verify or fix it); a last phase without items is one agent that reads every \
         result and writes the synthesis. Size it to the task: under 5 agents for something small, \
         around 10 usually, more only when the items call for it. Each agent starts with an empty \
         context: its goal must be self-contained.\n\
         When the task fits in this conversation, or its steps depend on each other, do it yourself \
         without `{TOOL}`.]"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mode_is_asked_by_its_name_next_to_the_word_mode() {
        let k = keyword();
        assert!(k.is_ascii() && !k.contains(' '), "one plain word: {k}");
        for yes in [
            format!("En mode {NAME} : relis tous les tests"),
            format!("{} MODE, check every file", NAME.to_uppercase()),
            format!("relis src/ (mode « {k} »)"),
        ] {
            assert!(mentioned(&yes), "{yes}");
        }
        for no in [
            format!("transpose the {k}"),
            format!("add windows to the CI {k}, then the dark mode"),
            format!("mode {k}s"),
            String::new(),
        ] {
            assert!(!mentioned(&no), "{no}");
        }
        let web = include_str!("../../../web/src/lib/fanOut.ts");
        assert!(
            web.contains(&format!("export const FAN_NAME = \"{NAME}\";")),
            "the WebUI says another name"
        );
        assert_eq!(fold("Nue\u{301}e À"), "nuee a");
    }
}
