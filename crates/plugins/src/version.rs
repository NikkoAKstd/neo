//! Gate `requires_neo` : comparateurs de version sans dépendance PEP 440.

use std::cmp::Ordering;
use std::sync::OnceLock;

use regex::Regex;

/// Version de neo, qui suit la numérotation de hermes-agent dont elle reprend le contrat.
pub fn running_neo_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub(crate) fn comparator_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*(>=|<=|==|!=|>|<)\s*(.+?)\s*$").expect("regex"))
}

/// `v1.2.3-rc1`, `1.2.3rc1`, `1.2.3.post1` donnent `(1, 2, 3)` ; `None` si un segment n'a pas de
/// chiffres de tête. Les suffixes PEP 440 collés à un segment (`0rc1`) sont ignorés : une cible rc
/// bloque toujours, une version courante rc ne désactive pas tous les gates.
pub(crate) fn version_tuple(v: &str) -> Option<(u64, u64, u64)> {
    let trimmed = v.trim().trim_start_matches('v');
    let core = trimmed.split(['-', '+']).next().unwrap_or("");
    let mut parts: Vec<&str> = core.split('.').collect();
    while parts.len() < 3 {
        parts.push("0");
    }
    let mut out = [0u64; 3];
    for (slot, seg) in out.iter_mut().zip(parts.iter().take(3)) {
        let digits: String = seg
            .trim()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        *slot = digits.parse().ok()?;
    }
    Some((out[0], out[1], out[2]))
}

/// Clauses `>=`, `>`, `<=`, `<`, `==`, `!=` (virgule = ET ; version nue = `>=`). Une version
/// illisible est permissive.
pub fn version_satisfies(spec: &str, current: &str) -> bool {
    let Some(cur) = version_tuple(current) else {
        return true;
    };
    for clause in spec.split(',').map(str::trim).filter(|c| !c.is_empty()) {
        let (op, target) = match comparator_re().captures(clause) {
            Some(c) => (c[1].to_string(), c[2].to_string()),
            None => (">=".to_string(), clause.to_string()),
        };
        let Some(tgt) = version_tuple(&target) else {
            continue;
        };
        let ord = cur.cmp(&tgt);
        let ok = match op.as_str() {
            ">=" => ord != Ordering::Less,
            "<=" => ord != Ordering::Greater,
            "==" => ord == Ordering::Equal,
            "!=" => ord != Ordering::Equal,
            ">" => ord == Ordering::Greater,
            _ => ord == Ordering::Less,
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Raison bloquante quand `requires_neo` refuse la version courante.
pub fn requires_neo_error(spec: &str, current: &str) -> Option<String> {
    if spec.is_empty() || version_satisfies(spec, current) {
        None
    } else {
        Some(format!("requires neo {spec}, running {current}"))
    }
}
