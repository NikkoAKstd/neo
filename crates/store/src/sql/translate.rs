//! Traduction du SQL du store (dialecte SQLite) vers PostgreSQL, et liaison des paramètres.
//!
//! Le store écrit son SQL pour SQLite. Plutôt que de dupliquer ~400 requêtes, la connexion
//! PostgreSQL passe chacune par [`translate`] (quelques réécritures lexicales, sûres parce que
//! faites sur des jetons : jamais dans une chaîne ni un identifiant entre guillemets), puis par
//! [`bind`], qui remplace chaque `?`/`?N` par un littéral correctement échappé. Ce qui ne se
//! traduit pas mécaniquement est écrit dans le source sous une forme valable des deux côtés.
//!
//! Réécritures :
//! - `INSERT OR IGNORE INTO …` → `INSERT INTO … ON CONFLICT DO NOTHING` ;
//! - `LIKE` → `ILIKE` (le `LIKE` de SQLite ignore la casse ASCII) ;
//! - `COLLATE NOCASE` retiré (les colonnes concernées sont en `CITEXT` côté PostgreSQL) ;
//! - `MAX(a, b)` / `MIN(a, b)` (scalaires) → `GREATEST` / `LEAST` ;
//! - `json_each` → `jsonb_array_elements_text`, `json_array_length` → `jsonb_array_length`,
//!   `ifnull` → `coalesce`, `instr` → `strpos` ;
//! - `IS ?` / `IS NOT ?` → `IS NOT DISTINCT FROM ?` / `IS DISTINCT FROM ?` ;
//! - `LIMIT -1` (et un `LIMIT ?` lié à un négatif) → `LIMIT ALL` ;
//! - `strftime('%s','now')` → l'époque en secondes ; `date(x, 'unixepoch')` → `YYYY-MM-DD` UTC ;
//! - `CAST(… AS INTEGER)` → `BIGINT`, `AS REAL` → `DOUBLE PRECISION` ;
//! - `==` → `=`, `TRUE`/`FALSE` → `1`/`0` (les booléens sont des entiers, comme dans SQLite).

use rusqlite::types::Value;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    /// Littéral chaîne, guillemets compris.
    Str(String),
    /// Identifiant entre guillemets doubles, guillemets compris.
    Quoted(String),
    /// `?N` (Some) ou `?` (None).
    Param(Option<usize>),
    Num(String),
    Sym(String),
    Ws,
    /// `hex(randomblob(N))` : N octets aléatoires tirés à la liaison, en hexadécimal.
    RandomHex {
        bytes: usize,
        upper: bool,
    },
}

fn lex(sql: &str) -> Vec<Tok> {
    let c: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            while i < c.len() && c[i].is_whitespace() {
                i += 1;
            }
            out.push(Tok::Ws);
        } else if ch == '-' && c.get(i + 1) == Some(&'-') {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            out.push(Tok::Ws);
        } else if ch == '/' && c.get(i + 1) == Some(&'*') {
            i += 2;
            while i < c.len() && !(c[i] == '*' && c.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i = (i + 2).min(c.len());
            out.push(Tok::Ws);
        } else if ch == '\'' || ch == '"' {
            let start = i;
            i += 1;
            loop {
                if i >= c.len() {
                    break;
                }
                if c[i] == ch {
                    if c.get(i + 1) == Some(&ch) {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            let s: String = c[start..i].iter().collect();
            out.push(if ch == '\'' {
                Tok::Str(s)
            } else {
                Tok::Quoted(s)
            });
        } else if ch == '?' {
            i += 1;
            let start = i;
            while i < c.len() && c[i].is_ascii_digit() {
                i += 1;
            }
            let n: String = c[start..i].iter().collect();
            out.push(Tok::Param(n.parse().ok()));
        } else if ch.is_alphabetic() || ch == '_' {
            let start = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '$') {
                i += 1;
            }
            out.push(Tok::Word(c[start..i].iter().collect()));
        } else if ch.is_ascii_digit() {
            let start = i;
            while i < c.len() && (c[i].is_ascii_alphanumeric() || c[i] == '.') {
                i += 1;
            }
            out.push(Tok::Num(c[start..i].iter().collect()));
        } else {
            let two: String = c[i..(i + 2).min(c.len())].iter().collect();
            if ["!=", "<>", "<=", ">=", "==", "||", "::"].contains(&two.as_str()) {
                out.push(Tok::Sym(two));
                i += 2;
            } else {
                out.push(Tok::Sym(ch.to_string()));
                i += 1;
            }
        }
    }
    out
}

fn is_word(t: Option<&Tok>, w: &str) -> bool {
    matches!(t, Some(Tok::Word(x)) if x.eq_ignore_ascii_case(w))
}

fn is_sym(t: Option<&Tok>, s: &str) -> bool {
    matches!(t, Some(Tok::Sym(x)) if x == s)
}

/// Les jetons significatifs (sans les blancs), réécrits.
fn rewrite(toks: Vec<Tok>) -> Vec<Tok> {
    let t: Vec<Tok> = toks.into_iter().filter(|t| *t != Tok::Ws).collect();
    let mut out: Vec<Tok> = Vec::with_capacity(t.len() + 8);
    let mut ignore = false;
    let mut i = 0;
    let w = |s: &str| Tok::Word(s.to_owned());
    while i < t.len() {
        let cur = &t[i];
        // lower(hex(randomblob(N))) / hex(randomblob(N))
        if let Some((tok, used)) = random_hex(&t, i) {
            out.push(tok);
            i += used;
            continue;
        }
        // INSERT OR IGNORE
        if is_word(Some(cur), "INSERT")
            && is_word(t.get(i + 1), "OR")
            && is_word(t.get(i + 2), "IGNORE")
        {
            out.push(w("INSERT"));
            ignore = true;
            i += 3;
            continue;
        }
        if let Tok::Word(x) = cur {
            let up = x.to_ascii_uppercase();
            match up.as_str() {
                "LIKE" => {
                    out.push(w("ILIKE"));
                    i += 1;
                    continue;
                }
                "COLLATE" if matches!(t.get(i + 1), Some(Tok::Word(n)) if n.eq_ignore_ascii_case("NOCASE") || n.eq_ignore_ascii_case("BINARY")) =>
                {
                    i += 2;
                    continue;
                }
                "TRUE" | "FALSE" if !is_word(out.last(), "IS") => {
                    out.push(Tok::Num(if up == "TRUE" { "1" } else { "0" }.into()));
                    i += 1;
                    continue;
                }
                "MAX" | "MIN" if is_sym(t.get(i + 1), "(") && has_top_level_comma(&t, i + 1) => {
                    out.push(w(if up == "MAX" { "GREATEST" } else { "LEAST" }));
                    i += 1;
                    continue;
                }
                "JSON_EACH" => {
                    out.push(w("jsonb_array_elements_text"));
                    i += 1;
                    continue;
                }
                "JSON_ARRAY_LENGTH" => {
                    out.push(w("jsonb_array_length"));
                    i += 1;
                    continue;
                }
                "IFNULL" => {
                    out.push(w("coalesce"));
                    i += 1;
                    continue;
                }
                "INSTR" if is_sym(t.get(i + 1), "(") => {
                    out.push(w("strpos"));
                    i += 1;
                    continue;
                }
                "IS" => {
                    if matches!(t.get(i + 1), Some(Tok::Param(_))) {
                        out.extend([w("IS"), w("NOT"), w("DISTINCT"), w("FROM")]);
                        i += 1;
                        continue;
                    }
                    if is_word(t.get(i + 1), "NOT") && matches!(t.get(i + 2), Some(Tok::Param(_))) {
                        out.extend([w("IS"), w("DISTINCT"), w("FROM")]);
                        i += 2;
                        continue;
                    }
                }
                "LIMIT"
                    if is_sym(t.get(i + 1), "-")
                        && matches!(t.get(i + 2), Some(Tok::Num(n)) if n == "1") =>
                {
                    out.extend([w("LIMIT"), w("ALL")]);
                    i += 3;
                    continue;
                }
                "AS" if is_word(t.get(i + 1), "INTEGER") => {
                    out.extend([w("AS"), w("BIGINT")]);
                    i += 2;
                    continue;
                }
                "AS" if is_word(t.get(i + 1), "REAL") => {
                    out.extend([w("AS"), w("DOUBLE"), w("PRECISION")]);
                    i += 2;
                    continue;
                }
                "STRFTIME"
                    if is_sym(t.get(i + 1), "(")
                        && t.get(i + 2) == Some(&Tok::Str("'%s'".into()))
                        && is_sym(t.get(i + 3), ",")
                        && t.get(i + 4) == Some(&Tok::Str("'now'".into()))
                        && is_sym(t.get(i + 5), ")") =>
                {
                    out.extend(
                        lex("CAST(EXTRACT(EPOCH FROM now()) AS BIGINT)")
                            .into_iter()
                            .filter(|t| *t != Tok::Ws),
                    );
                    i += 6;
                    continue;
                }
                "DATE"
                    if is_sym(t.get(i + 1), "(")
                        && t.get(i + 2) == Some(&Tok::Str("'now'".into())) =>
                {
                    if let Some(close) = matching_paren(&t, i + 1) {
                        // date('now') / date('now', modificateur) : le jour UTC, en texte.
                        let mut day = lex("(now() AT TIME ZONE 'UTC')");
                        if is_sym(t.get(i + 3), ",") {
                            day.extend(lex(" + CAST("));
                            day.extend(rewrite(t[i + 4..close].to_vec()));
                            day.extend(lex(" AS INTERVAL)"));
                        }
                        out.extend([w("to_char"), Tok::Sym("(".into())]);
                        out.extend(day.into_iter().filter(|t| *t != Tok::Ws));
                        out.extend(lex(", 'YYYY-MM-DD')").into_iter().filter(|t| *t != Tok::Ws));
                        i = close + 1;
                        continue;
                    }
                }
                "DATE" if is_sym(t.get(i + 1), "(") => {
                    if let Some(close) = matching_paren(&t, i + 1) {
                        if close >= 3
                            && t[close - 1] == Tok::Str("'unixepoch'".into())
                            && is_sym(t.get(close - 2), ",")
                        {
                            let inner = rewrite(t[i + 2..close - 2].to_vec());
                            out.extend([
                                w("to_char"),
                                Tok::Sym("(".into()),
                                w("to_timestamp"),
                                Tok::Sym("(".into()),
                            ]);
                            out.extend(inner);
                            out.extend(
                                lex(") AT TIME ZONE 'UTC', 'YYYY-MM-DD')")
                                    .into_iter()
                                    .filter(|t| *t != Tok::Ws),
                            );
                            i = close + 1;
                            continue;
                        }
                    }
                }
                "BEGIN" if i == 0 => {
                    out.push(w("BEGIN"));
                    i += 1;
                    if matches!(t.get(i), Some(Tok::Word(m)) if ["IMMEDIATE", "EXCLUSIVE", "DEFERRED"].iter().any(|k| m.eq_ignore_ascii_case(k)))
                    {
                        i += 1;
                    }
                    continue;
                }
                _ => {}
            }
        }
        if is_sym(Some(cur), "==") {
            out.push(Tok::Sym("=".into()));
            i += 1;
            continue;
        }
        out.push(cur.clone());
        i += 1;
    }
    qualify_upsert(&mut out);
    if ignore {
        while is_sym(out.last(), ";") {
            out.pop();
        }
        let clause = [w("ON"), w("CONFLICT"), w("DO"), w("NOTHING")];
        let mut depth = 0i32;
        let mut at = out.len();
        for (k, tok) in out.iter().enumerate() {
            match tok {
                Tok::Sym(s) if s == "(" => depth += 1,
                Tok::Sym(s) if s == ")" => depth -= 1,
                Tok::Word(x) if depth == 0 && x.eq_ignore_ascii_case("RETURNING") => {
                    at = k;
                    break;
                }
                _ => {}
            }
        }
        out.splice(at..at, clause);
    }
    out
}

/// `hex(randomblob(N))`, éventuellement dans `lower(…)` ; rend le jeton et le nombre consommé.
fn random_hex(t: &[Tok], i: usize) -> Option<(Tok, usize)> {
    let lowered = is_word(t.get(i), "LOWER") && is_sym(t.get(i + 1), "(");
    let at = if lowered { i + 2 } else { i };
    if !(is_word(t.get(at), "HEX")
        && is_sym(t.get(at + 1), "(")
        && is_word(t.get(at + 2), "RANDOMBLOB")
        && is_sym(t.get(at + 3), "("))
    {
        return None;
    }
    let Some(Tok::Num(n)) = t.get(at + 4) else {
        return None;
    };
    let bytes: usize = n.parse().ok().filter(|b| (1..=64).contains(b))?;
    if !(is_sym(t.get(at + 5), ")") && is_sym(t.get(at + 6), ")")) {
        return None;
    }
    if lowered && !is_sym(t.get(at + 7), ")") {
        return None;
    }
    let used = if lowered { 10 } else { 7 };
    Some((
        Tok::RandomHex {
            bytes,
            upper: !lowered,
        },
        used,
    ))
}

/// Dans `INSERT INTO t … ON CONFLICT … DO UPDATE SET a = a + 1`, PostgreSQL juge `a` ambigu (la
/// ligne existante ou `excluded`) ; SQLite y lit la ligne existante. Les colonnes affectées, citées
/// sans préfixe à droite d'une affectation, sont donc qualifiées par la table : `t.a`.
fn qualify_upsert(t: &mut Vec<Tok>) {
    let Some(table) = t.windows(3).find_map(|w| match w {
        [Tok::Word(a), Tok::Word(b), Tok::Word(name)]
            if a.eq_ignore_ascii_case("INSERT") && b.eq_ignore_ascii_case("INTO") =>
        {
            Some(name.clone())
        }
        _ => None,
    }) else {
        return;
    };
    let Some(set) = (0..t.len().saturating_sub(2)).find(|&k| {
        is_word(t.get(k), "DO") && is_word(t.get(k + 1), "UPDATE") && is_word(t.get(k + 2), "SET")
    }) else {
        return;
    };
    let start = set + 3;
    let mut end = t.len();
    let mut depth = 0i32;
    let mut targets = Vec::new();
    let mut expect_target = true;
    for k in start..t.len() {
        match &t[k] {
            Tok::Sym(x) if x == "(" => depth += 1,
            Tok::Sym(x) if x == ")" => depth -= 1,
            Tok::Sym(x) if x == "," && depth == 0 => expect_target = true,
            Tok::Word(w)
                if depth == 0
                    && (w.eq_ignore_ascii_case("WHERE") || w.eq_ignore_ascii_case("RETURNING")) =>
            {
                end = k;
                break;
            }
            Tok::Word(w) if expect_target && depth == 0 && is_sym(t.get(k + 1), "=") => {
                targets.push(w.to_ascii_lowercase());
                expect_target = false;
            }
            _ => {}
        }
    }
    let mut k = start;
    let mut lhs = true;
    let mut depth = 0i32;
    while k < end {
        match &t[k] {
            Tok::Sym(x) if x == "(" => depth += 1,
            Tok::Sym(x) if x == ")" => depth -= 1,
            Tok::Sym(x) if x == "," && depth == 0 => lhs = true,
            Tok::Sym(x) if x == "=" && lhs => lhs = false,
            Tok::Word(w)
                if !lhs
                    && targets.contains(&w.to_ascii_lowercase())
                    && !is_sym(t.get(k.wrapping_sub(1)), ".")
                    && !is_sym(t.get(k + 1), "(") =>
            {
                let col = w.clone();
                t.splice(
                    k..=k,
                    [
                        Tok::Word(table.clone()),
                        Tok::Sym(".".into()),
                        Tok::Word(col),
                    ],
                );
                k += 2;
                end += 2;
            }
            _ => {}
        }
        k += 1;
    }
}

fn matching_paren(t: &[Tok], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (k, tok) in t.iter().enumerate().skip(open) {
        if is_sym(Some(tok), "(") {
            depth += 1;
        } else if is_sym(Some(tok), ")") {
            depth -= 1;
            if depth == 0 {
                return Some(k);
            }
        }
    }
    None
}

fn has_top_level_comma(t: &[Tok], open: usize) -> bool {
    let Some(close) = matching_paren(t, open) else {
        return false;
    };
    let mut depth = 0;
    for tok in &t[open + 1..close] {
        match tok {
            Tok::Sym(s) if s == "(" => depth += 1,
            Tok::Sym(s) if s == ")" => depth -= 1,
            Tok::Sym(s) if s == "," && depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// Une requête traduite, ses paramètres pas encore liés.
#[derive(Debug, Clone)]
pub struct Translated(Vec<Tok>);

pub fn translate(sql: &str) -> Translated {
    Translated(rewrite(lex(sql)))
}

/// Le texte de la requête, chaque paramètre remplacé par son littéral.
pub fn bind(q: &Translated, values: &[Value]) -> Result<String, String> {
    let mut s = String::with_capacity(q.0.len() * 6);
    let mut next = 0usize;
    let mut prev: Option<&Tok> = None;
    let mut seen_where = false;
    for (at, tok) in q.0.iter().enumerate() {
        if is_word(Some(tok), "WHERE") {
            seen_where = true;
        }
        let piece: String = match tok {
            Tok::Word(x) | Tok::Str(x) | Tok::Quoted(x) | Tok::Num(x) | Tok::Sym(x) => x.clone(),
            Tok::Ws => " ".into(),
            Tok::RandomHex { bytes, upper } => {
                use ring::rand::SecureRandom;
                let mut buf = vec![0u8; *bytes];
                ring::rand::SystemRandom::new()
                    .fill(&mut buf)
                    .map_err(|_| "the system random source failed".to_owned())?;
                let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
                format!("'{}'", if *upper { hex.to_uppercase() } else { hex })
            }
            Tok::Param(n) => {
                let idx = match n {
                    Some(n) => {
                        next = next.max(*n);
                        n.checked_sub(1).ok_or("parameter ?0 does not exist")?
                    }
                    None => {
                        next += 1;
                        next - 1
                    }
                };
                let v = values
                    .get(idx)
                    .ok_or_else(|| format!("missing value for parameter {}", idx + 1))?;
                if is_word(prev, "LIMIT") && matches!(v, Value::Integer(i) if *i < 0) {
                    "ALL".into()
                } else if seen_where && matches!(v, Value::Text(t) if t.contains('\0')) {
                    // PostgreSQL stores no NUL in a text: in a condition, such a value matches no
                    // row (what SQLite answers too, for keys that cannot hold one). Written, it
                    // stays an error (`literal`).
                    "NULL".into()
                } else if matches!(v, Value::Integer(_)) && is_condition(prev, q.0.get(at + 1)) {
                    // Un booléen Rust (lié en 0/1) employé comme condition : `WHEN ?1 AND …`.
                    format!("({} <> 0)", literal(v)?)
                } else {
                    literal(v)?
                }
            }
        };
        if needs_space(prev, tok) {
            s.push(' ');
        }
        s.push_str(&piece);
        prev = Some(tok);
    }
    Ok(s)
}

/// Le paramètre entre `prev` et `next` est-il une condition à lui seul ?
fn is_condition(prev: Option<&Tok>, next: Option<&Tok>) -> bool {
    let joins = ["AND", "OR"].iter().any(|w| is_word(next, w));
    let before = ["WHEN", "AND", "OR", "NOT", "WHERE"]
        .iter()
        .any(|w| is_word(prev, w))
        || (is_sym(prev, "(") && joins);
    let after = next.is_none()
        || is_sym(next, ")")
        || ["AND", "OR", "THEN", "ORDER", "GROUP", "LIMIT"]
            .iter()
            .any(|w| is_word(next, w));
    before && after
}

fn needs_space(prev: Option<&Tok>, cur: &Tok) -> bool {
    let Some(p) = prev else { return false };
    let tight_after = matches!(p, Tok::Sym(s) if s == "(" || s == "." || s == "::");
    let tight_before = matches!(cur, Tok::Sym(s) if s == ")" || s == "," || s == "." || s == ";" || s == "::")
        || (matches!(cur, Tok::Sym(s) if s == "(") && matches!(p, Tok::Word(_)));
    !(tight_after || tight_before)
}

/// Un littéral PostgreSQL pour une valeur liée. Les chaînes sont échappées en doublant les
/// apostrophes : la connexion fixe `standard_conforming_strings = on`, où l'antislash n'a pas de
/// sens particulier. Un octet nul (refusé par PostgreSQL dans un texte) est une erreur.
pub fn literal(v: &Value) -> Result<String, String> {
    Ok(match v {
        Value::Null => "NULL".into(),
        Value::Integer(i) if *i < 0 => format!("({i})"),
        Value::Integer(i) => i.to_string(),
        Value::Real(f) if f.is_nan() => "CAST('NaN' AS DOUBLE PRECISION)".into(),
        Value::Real(f) if f.is_infinite() => {
            format!(
                "CAST('{}Infinity' AS DOUBLE PRECISION)",
                if *f < 0.0 { "-" } else { "" }
            )
        }
        Value::Real(f) => format!("CAST({f:?} AS DOUBLE PRECISION)"),
        Value::Text(t) => {
            if t.contains('\0') {
                return Err("text value contains a NUL byte".into());
            }
            format!("'{}'", t.replace('\'', "''"))
        }
        Value::Blob(b) => {
            let mut h = String::with_capacity(b.len() * 2 + 16);
            h.push_str("'\\x");
            for byte in b {
                h.push_str(&format!("{byte:02x}"));
            }
            h.push_str("'::bytea");
            h
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(sql: &str, v: &[Value]) -> String {
        bind(&translate(sql), v).unwrap()
    }

    #[test]
    fn placeholders_become_escaped_literals() {
        assert_eq!(
            tr(
                "SELECT a FROM t WHERE b = ?1 AND c = ?2 AND d = ?1",
                &[Value::Text("x'y".into()), Value::Integer(-3)]
            ),
            "SELECT a FROM t WHERE b = 'x''y' AND c = (-3) AND d = 'x''y'"
        );
        assert_eq!(
            tr("VALUES (?, ?)", &[Value::Null, Value::Blob(vec![1, 255])]),
            "VALUES(NULL, '\\x01ff'::bytea)"
        );
        // A `?` inside a string literal is text, not a parameter.
        assert_eq!(
            tr("SELECT '?' || ?1", &[Value::Integer(2)]),
            "SELECT '?' || 2"
        );
        assert!(literal(&Value::Text("a\0b".into())).is_err());
        assert!(bind(
            &translate("INSERT INTO t(a) VALUES(?1)"),
            &[Value::Text("a\0b".into())]
        )
        .is_err());
        assert_eq!(
            tr(
                "SELECT a FROM t WHERE id = ?1",
                &[Value::Text("a\0b".into())]
            ),
            "SELECT a FROM t WHERE id = NULL"
        );
    }

    #[test]
    fn sqlite_idioms_are_rewritten() {
        assert_eq!(
            tr(
                "INSERT OR IGNORE INTO t (a) VALUES (?1)",
                &[Value::Integer(1)]
            ),
            "INSERT INTO t(a) VALUES(1) ON CONFLICT DO NOTHING"
        );
        assert_eq!(
            tr("INSERT OR IGNORE INTO t (a) VALUES (1) RETURNING id", &[]),
            "INSERT INTO t(a) VALUES(1) ON CONFLICT DO NOTHING RETURNING id"
        );
        assert_eq!(
            tr(
                "SELECT MAX(a, ?1), MAX(b) FROM t WHERE n LIKE ?2 COLLATE NOCASE",
                &[Value::Integer(1), Value::Text("%x%".into())]
            ),
            "SELECT GREATEST(a, 1), MAX(b) FROM t WHERE n ILIKE '%x%'"
        );
        assert_eq!(
            tr("UPDATE t SET a = 1 WHERE b IS NOT ?1", &[Value::Null]),
            "UPDATE t SET a = 1 WHERE b IS DISTINCT FROM NULL"
        );
        assert_eq!(
            tr("SELECT a FROM t LIMIT -1 OFFSET ?1", &[Value::Integer(3)]),
            "SELECT a FROM t LIMIT ALL OFFSET 3"
        );
        assert_eq!(
            tr("SELECT a FROM t LIMIT ?1", &[Value::Integer(-1)]),
            "SELECT a FROM t LIMIT ALL"
        );
        assert_eq!(
            tr("SELECT date(s.created_at / 1000, 'unixepoch') AS key", &[]),
            "SELECT to_char(to_timestamp(s.created_at / 1000) AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS key"
        );
        assert_eq!(
            tr("VALUES (strftime('%s','now'), CAST(x AS INTEGER), CAST(y AS REAL))", &[]),
            "VALUES(CAST(EXTRACT(EPOCH FROM now()) AS BIGINT), CAST(x AS BIGINT), CAST(y AS DOUBLE PRECISION))"
        );
        assert_eq!(
            tr(
                "SELECT value FROM json_each(?1)",
                &[Value::Text("[]".into())]
            ),
            "SELECT value FROM jsonb_array_elements_text('[]')"
        );
        assert_eq!(tr("BEGIN IMMEDIATE", &[]), "BEGIN");
        assert_eq!(
            tr("SELECT 1 WHERE day >= date('now', ?1) OR day = date('now')", &[Value::Text("-7 days".into())]),
            "SELECT 1 WHERE day >= to_char((now() AT TIME ZONE 'UTC') + CAST('-7 days' AS INTERVAL), 'YYYY-MM-DD') \
             OR day = to_char((now() AT TIME ZONE 'UTC'), 'YYYY-MM-DD')"
        );
        assert_eq!(
            tr(
                "UPDATE t SET a = CASE WHEN ?1 AND b = ?1 THEN 1 END WHERE c IS NULL OR ?2",
                &[Value::Integer(1), Value::Integer(0)]
            ),
            "UPDATE t SET a = CASE WHEN (1 <> 0) AND b = 1 THEN 1 END WHERE c IS NULL OR (0 <> 0)"
        );
        assert_eq!(
            tr("INSERT INTO u(k, n) VALUES(?1, 1) ON CONFLICT(k) DO UPDATE SET n = n + excluded.n, m = COALESCE(excluded.m, m) WHERE n > 0", &[Value::Integer(5)]),
            "INSERT INTO u(k, n) VALUES(5, 1) ON CONFLICT(k) DO UPDATE SET n = u.n + excluded.n, m = COALESCE(excluded.m, u.m) WHERE n > 0"
        );
        let id = tr("SELECT lower(hex(randomblob(6)))", &[]);
        assert!(
            id.len() == "SELECT ''".len() + 12 && id.starts_with("SELECT '"),
            "{id}"
        );
        assert_ne!(id, tr("SELECT lower(hex(randomblob(6)))", &[]));
        assert_eq!(tr("SELECT 1 WHERE a == TRUE", &[]), "SELECT 1 WHERE a = 1");
    }
}
