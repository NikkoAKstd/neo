//! How the conversation search compares words: lowercase and without accents, so that `echeance` finds
//! `Échéance`. One character gives one character: an excerpt marked in the folded text is the same place in
//! the original.
//!
//! In SQL this is `neo_fold(text)`: a function of each SQLite connection, and one created by migration 0113 on
//! PostgreSQL. The two tables must stay the same.

/// Accented letters, and the letter each one is read as.
pub(crate) const ACCENTED: &str = "àâäáãåçéèêëíìîïñóòôöõúùûüýÿ";
pub(crate) const PLAIN: &str = "aaaaaaceeeeiiiinooooouuuuyy";

pub(crate) fn fold_char(c: char) -> char {
    // Most of a history: no table to read.
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let c = c.to_lowercase().next().unwrap_or(c);
    ACCENTED
        .chars()
        .zip(PLAIN.chars())
        .find_map(|(from, to)| (from == c).then_some(to))
        .unwrap_or(c)
}

pub(crate) fn fold(text: &str) -> String {
    text.chars().map(fold_char).collect()
}

/// A word without the plural ending, which a substring match then finds both ways: `contrats` is looked
/// for as `contrat`. Short words and words with digits stay as they are.
pub(crate) fn singular(word: &str) -> &str {
    if word.chars().count() < 5 || word.bytes().any(|b| b.is_ascii_digit()) {
        return word;
    }
    match word.strip_suffix(['s', 'x']) {
        // `process`, `access`: the ending is part of the word.
        Some(rest) if !rest.ends_with('s') => rest,
        _ => word,
    }
}

/// The common endings of French and English (those the document search ignores too), longest first.
const ENDINGS: [&str; 14] = [
    "ements", "ations", "ement", "ation", "ments", "ings", "ment", "ing", "ees", "ers", "ed", "ee",
    "er", "e",
];

/// A folded word without its plural or common ending: `facturation`, `facturer` and `factures` are all looked
/// for as `factur`. Five letters at least stay, so that `server` does not become `serv` and find `service`.
pub(crate) fn root(word: &str) -> &str {
    let word = singular(word);
    if word.bytes().any(|b| b.is_ascii_digit()) {
        return word;
    }
    ENDINGS
        .iter()
        .find_map(|e| {
            word.strip_suffix(e)
                .filter(|rest| rest.chars().count() >= 5)
        })
        .unwrap_or(word)
}

/// Registers `neo_fold` on a SQLite connection.
pub(crate) fn register(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    use rusqlite::functions::FunctionFlags;
    conn.create_scalar_function(
        "neo_fold",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| Ok(ctx.get_raw(0).as_str_or_null()?.map(fold)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_keeps_the_length_and_the_migration_uses_the_same_table() {
        assert_eq!(ACCENTED.chars().count(), PLAIN.chars().count());
        assert_eq!(fold("Échéance à Noël"), "echeance a noel");
        assert_eq!(fold("ÉCOLE").chars().count(), 5);
        assert_eq!(singular("contrats"), "contrat");
        assert_eq!(singular("process"), "process");
        assert_eq!(singular("cours"), "cour");
        assert_eq!(singular("bus"), "bus");
        assert_eq!(singular("e1234s"), "e1234s");
        for word in ["facturation", "facturer", "factures", "facture"] {
            assert_eq!(root(word), "factur", "{word}");
        }
        assert_eq!(root("deployments"), "deploy");
        assert_eq!(root("server"), "server");
        assert_eq!(root("process"), "process");
        assert_eq!(root("v1234ing"), "v1234ing");
        let sql = include_str!("../migrations/postgres/0113_search_fold.sql");
        assert!(sql.contains(ACCENTED) && sql.contains(PLAIN));
    }
}
