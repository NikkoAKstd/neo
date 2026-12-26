//! Titre automatique par le créneau auxiliaire `title_generation`.
//!
//! Deux temps, comme l'upstream (`agent/title_generator.py`) : le titre « dérivé » du premier
//! message est posé tout de suite (comportement d'avant) ; quand le créneau `title_generation` du
//! profil est RÉGLÉ, un appel au modèle auxiliaire le remplace ensuite par un vrai titre court.
//! Sans créneau réglé (« auto ») aucun appel n'est fait : un coût de plus à chaque nouvelle session
//! serait une surprise. Le titre du modèle ne remplace que le titre dérivé : jamais un titre posé
//! par l'utilisateur. Un échec garde le titre dérivé (journal : classe fixe, sans contenu).

use neo_core::llm::ChatMessage;
use serde_json::{json, Value};

use super::{SessionLayer, SessionRef};
use crate::aux_model::{model_for_session, session_allowed, ModelSource};
use neo_store::SessionId;

/// Texte du premier message donné au modèle (`MAX_TITLE_INPUT_CHARS`).
const MAX_INPUT_CHARS: usize = 1000;
const MAX_TITLE_CHARS: usize = 80;
const MAX_TITLE_WORDS: usize = 12;
const MAX_CJK_CHARS: usize = 20;
const MAX_UNPUNCTUATED_CJK_CHARS: usize = 40;
/// Titres d'exemple du prompt : un modèle qui les recopie n'a rien dit de la session.
const EXAMPLE_ECHOES: [&str; 3] = [
    "fix login button on mobile",
    "postgres connection pool exhaustion",
    "code changes",
];

const PROMPT: &str = "You name chat sessions. Given the user's opening message, write a title \
that lets them find this conversation again in a list.\n\nRules:\n\
- 3 to 7 words, sentence case (capitalize only the first word and proper nouns).\n\
- Name what the user wants DONE, not that they asked a question.\n\
- Keep technical terms, filenames, numbers, and error codes exact.\n\
- No trailing punctuation, no quotes, no 'Title:' prefix.\n\
- Never answer the message. Name it.\n\
- Write the title in the same language as the user's message.\n\
Good: {\"title\": \"Fix login button on mobile\"}\n\
Too vague: {\"title\": \"Code changes\"}\n\n\
Reply with JSON only: {\"title\": \"...\"}";

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3000..=0x303f | 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff
        | 0xac00..=0xd7af | 0xff01..=0xff9f | 0x20000..=0x3134f)
}

/// Retire les blocs `<think>…</think>` (et un bloc non fermé : tout ce qui suit).
fn strip_think(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("<think>") {
        out.push_str(&rest[..i]);
        match rest[i..].find("</think>") {
            Some(j) => rest = &rest[i + j + "</think>".len()..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn json_title(raw: &str) -> Option<String> {
    let v: Value = serde_json::from_str(raw).ok()?;
    Some(v.get("title")?.as_str()?.trim().to_owned())
}

/// Le titre que dit la réponse du modèle, ou `None` (réponse inutilisable : texte vide, JSON tronqué,
/// réponse à la question au lieu d'un titre, recopie d'un exemple).
pub fn clean_title(content: &str) -> Option<String> {
    let mut raw = content.trim().to_owned();
    if let Some(inner) = raw.strip_prefix("```").and_then(|r| r.strip_suffix("```")) {
        raw = inner.trim_start_matches("json").trim().to_owned();
    }
    let title = match json_title(&raw) {
        Some(t) => t,
        None => {
            if raw.starts_with("{\"") || raw.starts_with("[\"") || raw.starts_with("```") {
                return None; // sortie structurée coupée : jamais un titre
            }
            let text = strip_think(&raw);
            let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
            let line = match line.get(..6) {
                Some(p) if p.eq_ignore_ascii_case("title:") => line[6..].trim(),
                _ => line,
            };
            line.trim_matches(|c| c == '"' || c == '\'')
                .trim()
                .to_owned()
        }
    };
    let collapsed = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut t = collapsed
        .trim_matches(|c| c == '"' || c == '\'')
        .trim_end_matches(['.', '!', ',', ';', ':'])
        .to_owned();
    if t.chars().count() > MAX_TITLE_CHARS {
        t = t
            .chars()
            .take(MAX_TITLE_CHARS - 3)
            .collect::<String>()
            .trim_end()
            .to_owned()
            + "...";
    }
    if t.is_empty() || answer_shaped(&t) {
        return None;
    }
    let norm: String = t
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    if EXAMPLE_ECHOES.contains(&norm.as_str()) {
        return None;
    }
    Some(t)
}

/// Le modèle a répondu au lieu de titrer : trop de mots, ou une phrase en CJK.
fn answer_shaped(t: &str) -> bool {
    if t.split_whitespace().count() > MAX_TITLE_WORDS {
        return true;
    }
    let cjk = t.chars().filter(|c| is_cjk(*c)).count();
    let sentence = t.contains(['。', '!', '?', ',', '！', '？', '，']);
    cjk > MAX_UNPUNCTUATED_CJK_CHARS || (cjk > MAX_CJK_CHARS && sentence)
}

/// Lance [`upgrade`] en tâche de fond (hors du tour).
pub(super) fn spawn_upgrade(
    layer: std::sync::Arc<SessionLayer>,
    session: SessionRef,
    derived: String,
    first_message: String,
) {
    tokio::spawn(upgrade(layer, session, derived, first_message));
}

/// Remplace le titre dérivé `derived` par un titre du modèle auxiliaire, si le créneau est réglé.
async fn upgrade(
    layer: std::sync::Arc<SessionLayer>,
    session: SessionRef,
    derived: String,
    first_message: String,
) {
    let id = SessionId(session.stored_id.clone());
    let Ok(rec) = layer.store.get_session(&id).await else {
        return;
    };
    let aux = model_for_session(
        &layer.store,
        &layer.root_config,
        "title",
        &id,
        &rec.profile,
        &rec.model,
    )
    .await;
    // Pas de titre par modèle sans choix explicite (créneau ou `routing.title`) : pas de coût caché.
    if !matches!(aux.source, ModelSource::Slot | ModelSource::Routing) {
        return;
    }
    let input: String = first_message.chars().take(MAX_INPUT_CHARS).collect();
    let msg = |role: &str, content: &str| ChatMessage {
        role: role.into(),
        content: content.into(),
        tool_calls: None,
        tool_call_id: None,
    };
    let allowed = session_allowed(
        &layer.store,
        &layer.root_config,
        &layer.profiles,
        &id,
        &rec.profile,
    )
    .await;
    let trace = layer
        .tracing
        .get()
        .and_then(|t| t.latest(&session.stored_id));
    let call = layer.agent.complete_text_limited(
        &aux.model,
        vec![msg("system", PROMPT), msg("user", &input)],
        allowed,
    );
    let reply = neo_core::trace::within(trace, call).await;
    let title = match reply.ok().as_deref().and_then(clean_title) {
        Some(t) => t,
        None => {
            layer
                .log
                .warn("title generation failed class=unusable_reply");
            return;
        }
    };
    // Only the derived title is replaced: a title the user set meanwhile stays.
    let still_derived = layer
        .store
        .get_session(&id)
        .await
        .is_ok_and(|r| r.title.as_deref() == Some(derived.as_str()));
    if still_derived && layer.store.set_title(&id, &title).await.is_ok() {
        session.broadcast(
            "session.title",
            json!({"session_id": session.stored_id, "title": title}),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::clean_title;

    #[test]
    fn json_fences_prefix_and_quotes() {
        assert_eq!(
            clean_title(r#"{"title": "Fix the parser."}"#).as_deref(),
            Some("Fix the parser")
        );
        assert_eq!(
            clean_title("```json\n{\"title\": \"Fix parser\"}\n```").as_deref(),
            Some("Fix parser")
        );
        assert_eq!(
            clean_title("Title: \"Fix parser\"\nmore").as_deref(),
            Some("Fix parser")
        );
    }

    #[test]
    fn think_blocks_never_reach_a_title() {
        // test_strips_think_blocks / test_strips_unterminated_think_block
        assert_eq!(
            clean_title("<think>reasoning</think>Fix parser").as_deref(),
            Some("Fix parser")
        );
        assert_eq!(clean_title("<think>reasoning that never ends"), None);
    }

    #[test]
    fn truncated_structured_output_is_not_a_title() {
        assert_eq!(clean_title("{\"title"), None);
        assert_eq!(clean_title("```json\n{\"ti"), None);
        assert_eq!(clean_title("   "), None);
    }

    #[test]
    fn long_titles_are_cut_and_answers_rejected() {
        let t = clean_title(&"word ".repeat(40).replace(' ', "x")).unwrap();
        assert!(t.chars().count() <= 80 && t.ends_with("..."));
        // test_rejects_answer_shaped_output : plus de 12 mots
        assert_eq!(clean_title("Sure, here is a long answer to your question about glass jars and how to recycle them"), None);
        assert!(clean_title("Recycle glass jars at home").is_some());
    }

    #[test]
    fn cjk_titles() {
        // test_accepts_a_short_cjk_title / test_rejects_a_cjk_sentence_or_an_overlong_run
        assert!(clean_title("クラウドストレージの同期エラーを解決する方法").is_some());
        assert_eq!(clean_title(&"这是一个很长的回答，".repeat(5)), None);
        assert_eq!(clean_title(&"汉".repeat(41)), None);
    }

    #[test]
    fn prompt_examples_are_not_titles_but_the_greeting_is() {
        // test_rejects_prompt_example_echo / test_friendly_greeting_example_is_allowed
        assert_eq!(
            clean_title(r#"{"title": "Fix login button on mobile"}"#),
            None
        );
        assert_eq!(clean_title("\"(Code changes)\""), None);
        assert!(clean_title(r#"{"title": "Friendly greeting"}"#).is_some());
        assert!(clean_title(r#"{"title": "Fix login redirect loop"}"#).is_some());
    }
}
