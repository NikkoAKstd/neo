//! Les cartes dans le terminal : approbation d'un appel d'outil et questions de `clarify`.
//!
//! Le serveur pose ces cartes sur le WebSocket. Ici, [`TerminalFront`] est installé comme
//! façade de [`neo_server::methods::approvals::ServerInteraction`] : la politique
//! (`approvals.*`, plancher, liste « toujours », yolo) a déjà tranché quand on est appelé ;
//! on ne demande que ce qu'elle laisse à l'utilisateur. Sans terminal (entrée redirigée),
//! rien ne peut répondre : refus, sauf si la politique ou `--yolo` autorise l'appel.

use std::sync::Arc;
use std::time::Duration;

use neo_core::{ApprovalDecision, ApprovalSpec, Question, TurnInteraction};
use tokio_util::sync::CancellationToken;

use crate::term::{Input, Terminal};
use crate::ui::Style;
use crate::util::{one_line, truncate};

pub struct TerminalFront {
    term: Arc<dyn Terminal>,
    timeout: Duration,
}

impl TerminalFront {
    /// `timeout` : attente maximale d'une réponse (`tools.approval_timeout_s`).
    pub fn new(term: Arc<dyn Terminal>, timeout: Duration) -> TerminalFront {
        TerminalFront { term, timeout }
    }
}

/// `o`/`y`/`once` : une fois ; `s`/`session` ; `a`/`always` ; le reste (vide compris) : refus.
pub fn parse_decision(answer: &str, spec: &ApprovalSpec) -> ApprovalDecision {
    match answer.trim().to_lowercase().as_str() {
        "o" | "y" | "yes" | "once" => ApprovalDecision::Once,
        "s" | "session" if spec.allow_session => ApprovalDecision::Session,
        "a" | "always" if spec.allow_permanent => ApprovalDecision::Always,
        _ => ApprovalDecision::Deny,
    }
}

/// Le texte de la carte (avant l'invite) : une carte jaune, la commande entière dessous.
pub fn approval_card(spec: &ApprovalSpec) -> String {
    approval_card_styled(spec, Style::new(crate::ui::color_wanted()))
}

pub fn approval_card_styled(spec: &ApprovalSpec, st: Style) -> String {
    let mut lines = Vec::new();
    if !spec.description.trim().is_empty() {
        lines.extend(wrap(&one_line(&spec.description), crate::ui::WIDTH - 4));
    }
    for line in spec.command.lines().take(12) {
        lines.push(format!("$ {}", truncate(line, 200)));
    }
    if spec.command.lines().count() > 12 {
        lines.push("…".to_owned());
    }
    format!(
        "\n{}",
        crate::ui::card(st, crate::ui::Tone::Warn, "Approval required", &lines)
    )
}

/// Cut between words, at most `width` characters per line (a longer word keeps its line).
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split(' ') {
        match lines.last_mut() {
            Some(l) if l.chars().count() + 1 + word.chars().count() <= width => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

fn approval_prompt(spec: &ApprovalSpec) -> String {
    let mut p = String::from("   [o]nce");
    if spec.allow_session {
        p.push_str(" / [s]ession");
    }
    if spec.allow_permanent {
        p.push_str(" / [a]lways");
    }
    p.push_str(" / [d]eny (default) > ");
    p
}

#[async_trait::async_trait]
impl TurnInteraction for TerminalFront {
    async fn approve(
        &self,
        _session: &str,
        spec: &ApprovalSpec,
        cancel: &CancellationToken,
    ) -> ApprovalDecision {
        // La carte prend la place de la ligne d'attente (le prochain événement la ramène).
        let _hold = crate::status::hold();
        self.term.say(&approval_card(spec));
        if !self.term.interactive() {
            self.term.say(
                "   denied: input is not a terminal (use --yolo, or `approvals` in config.yaml)\n",
            );
            return ApprovalDecision::Deny;
        }
        let prompt = approval_prompt(spec);
        tokio::select! {
            biased;
            _ = cancel.cancelled() => ApprovalDecision::Deny,
            _ = tokio::time::sleep(self.timeout) => {
                self.term.say("   no answer in time: denied\n");
                ApprovalDecision::Expired
            }
            input = self.term.read_line(&prompt, false) => match input {
                Input::Line(l) => parse_decision(&l, spec),
                Input::Interrupted | Input::Eof => ApprovalDecision::Deny,
            },
        }
    }

    async fn clarify(
        &self,
        _session: &str,
        questions: Vec<Question>,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, String> {
        if !self.term.interactive() {
            return Err("the attached client cannot answer questions".into());
        }
        let _hold = crate::status::hold();
        let mut answers = Vec::with_capacity(questions.len());
        for q in &questions {
            let mut card = question(&q.question);
            for (i, c) in q.choices.iter().enumerate() {
                card.push_str(&format!("   {}. {}\n", i + 1, one_line(c)));
            }
            self.term.say(&card);
            let hint = match (q.choices.is_empty(), q.multi_select) {
                (true, _) => "   > ",
                (false, false) => "   number or text > ",
                (false, true) => "   numbers (comma separated) or text > ",
            };
            let input = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err("the turn was interrupted".into()),
                _ = tokio::time::sleep(self.timeout) => return Err("the user did not answer in time".into()),
                input = self.term.read_line(hint, false) => input,
            };
            match input {
                Input::Line(l) => answers.push(resolve_answer(&l, q)),
                Input::Interrupted | Input::Eof => {
                    return Err("the user did not answer".into());
                }
            }
        }
        Ok(answers)
    }
}

/// The text of a question; a plan to approve keeps its lines.
fn question(text: &str) -> String {
    let mut lines = text.trim().lines().map(one_line);
    let mut card = format!("\n?  {}\n", lines.next().unwrap_or_default());
    for l in text.trim().lines().skip(1) {
        let shown: String = l.chars().filter(|c| !c.is_control()).collect();
        card.push_str(&format!("   {}\n", shown.trim_end()));
    }
    card
}

/// Un numéro (ou des numéros) vaut le(s) choix correspondant(s) ; sinon le texte tel quel.
pub fn resolve_answer(line: &str, q: &Question) -> String {
    let line = line.trim();
    if q.choices.is_empty() {
        return line.to_owned();
    }
    let picks: Option<Vec<&String>> = line
        .split(',')
        .map(|p| {
            p.trim()
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| q.choices.get(i))
        })
        .collect();
    match picks {
        Some(p) if !p.is_empty() && (q.multi_select || p.len() == 1) => {
            p.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
        }
        _ => line.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(session: bool, permanent: bool) -> ApprovalSpec {
        ApprovalSpec {
            command: "rm -rf build".into(),
            description: "delete".into(),
            pattern_key: "k".into(),
            allow_session: session,
            allow_permanent: permanent,
            tainted_by: Vec::new(),
        }
    }

    #[test]
    fn decisions_follow_what_the_card_offers() {
        let all = spec(true, true);
        assert_eq!(parse_decision("o", &all), ApprovalDecision::Once);
        assert_eq!(parse_decision(" Y ", &all), ApprovalDecision::Once);
        assert_eq!(parse_decision("s", &all), ApprovalDecision::Session);
        assert_eq!(parse_decision("always", &all), ApprovalDecision::Always);
        assert_eq!(parse_decision("", &all), ApprovalDecision::Deny);
        assert_eq!(parse_decision("whatever", &all), ApprovalDecision::Deny);
        let once_only = spec(false, false);
        assert_eq!(parse_decision("s", &once_only), ApprovalDecision::Deny);
        assert_eq!(parse_decision("a", &once_only), ApprovalDecision::Deny);
    }

    #[test]
    fn a_long_description_is_cut_between_words() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("extraordinary day", 5), ["extraordinary", "day"]);
        assert_eq!(wrap("short", 20), ["short"]);
    }

    #[test]
    fn numbers_pick_choices() {
        let q = Question {
            qid: "q0".into(),
            question: "?".into(),
            choices: vec!["red".into(), "blue".into()],
            multi_select: false,
        };
        assert_eq!(resolve_answer("2", &q), "blue");
        assert_eq!(resolve_answer("green", &q), "green");
        assert_eq!(resolve_answer("1,2", &q), "1,2");
        let multi = Question {
            multi_select: true,
            ..q.clone()
        };
        assert_eq!(resolve_answer("1, 2", &multi), "red, blue");
        assert_eq!(resolve_answer("9", &multi), "9");
    }
}
