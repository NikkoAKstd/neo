//! Diff unifié de textes et de dossiers de skills : ce que montrent les cartes d'approbation.
//!
//! Le diff est **complet** (aucune troncature silencieuse) : la carte montre exactement ce qui
//! sera écrit. Sur des fichiers énormes (plus de 4 millions de paires de lignes), on retombe sur
//! « tout retiré, tout ajouté », ce qui reste exact.

use super::fsutil::Files;

const CONTEXT: usize = 3;
const MAX_CELLS: usize = 4_000_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Keep,
    Del,
    Add,
}

fn ops(old: &[&str], new: &[&str]) -> Vec<(Op, usize, usize)> {
    let (n, m) = (old.len(), new.len());
    // Préfixe et suffixe communs d'abord : la plupart des éditions sont locales.
    let mut pre = 0;
    while pre < n && pre < m && old[pre] == new[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < n - pre && suf < m - pre && old[n - 1 - suf] == new[m - 1 - suf] {
        suf += 1;
    }
    let (a, b) = (&old[pre..n - suf], &new[pre..m - suf]);
    let mut out: Vec<(Op, usize, usize)> = (0..pre).map(|i| (Op::Keep, i, i)).collect();
    if a.len() * b.len() > MAX_CELLS {
        out.extend((0..a.len()).map(|i| (Op::Del, pre + i, 0)));
        out.extend((0..b.len()).map(|j| (Op::Add, 0, pre + j)));
    } else {
        let (la, lb) = (a.len(), b.len());
        let mut t = vec![0u32; (la + 1) * (lb + 1)];
        let w = lb + 1;
        for i in (0..la).rev() {
            for j in (0..lb).rev() {
                t[i * w + j] = if a[i] == b[j] {
                    t[(i + 1) * w + j + 1] + 1
                } else {
                    t[(i + 1) * w + j].max(t[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < la || j < lb {
            if i < la && j < lb && a[i] == b[j] {
                out.push((Op::Keep, pre + i, pre + j));
                i += 1;
                j += 1;
            } else if i < la && (j == lb || t[(i + 1) * w + j] >= t[i * w + j + 1]) {
                out.push((Op::Del, pre + i, 0));
                i += 1;
            } else {
                out.push((Op::Add, 0, pre + j));
                j += 1;
            }
        }
    }
    for k in 0..suf {
        out.push((Op::Keep, n - suf + k, m - suf + k));
    }
    out
}

fn lines(s: &str) -> Vec<&str> {
    if s.is_empty() {
        Vec::new()
    } else {
        s.split('\n').collect()
    }
}

/// Diff unifié de `old` vers `new` pour le fichier `path`. Texte vide si identiques.
pub fn unified_diff(path: &str, old: &str, new: &str) -> String {
    if old == new {
        return String::new();
    }
    let (ol, nl) = (lines(old), lines(new));
    let ops = ops(&ol, &nl);
    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, o)| o.0 != Op::Keep)
        .map(|(i, _)| i)
        .collect();
    let mut out = format!("--- a/{path}\n+++ b/{path}\n");
    let mut idx = 0;
    while idx < changed.len() {
        let start = changed[idx].saturating_sub(CONTEXT);
        let mut end = changed[idx];
        let mut last = idx;
        // Étend le hunk tant que le changement suivant est à moins de 2*CONTEXT lignes.
        while last + 1 < changed.len() && changed[last + 1] <= end + 2 * CONTEXT + 1 {
            last += 1;
            end = changed[last];
        }
        let stop = (end + CONTEXT + 1).min(ops.len());
        let (mut o_start, mut n_start) = (None, None);
        let (mut o_len, mut n_len) = (0, 0);
        let mut body = String::new();
        for (op, oi, ni) in &ops[start..stop] {
            match op {
                Op::Keep => {
                    o_start.get_or_insert(*oi);
                    n_start.get_or_insert(*ni);
                    o_len += 1;
                    n_len += 1;
                    body.push_str(&format!(" {}\n", ol[*oi]));
                }
                Op::Del => {
                    o_start.get_or_insert(*oi);
                    o_len += 1;
                    body.push_str(&format!("-{}\n", ol[*oi]));
                }
                Op::Add => {
                    n_start.get_or_insert(*ni);
                    n_len += 1;
                    body.push_str(&format!("+{}\n", nl[*ni]));
                }
            }
        }
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n{body}",
            o_start.map_or(0, |s| s + 1),
            o_len,
            n_start.map_or(0, |s| s + 1),
            n_len
        ));
        idx = last + 1;
    }
    out
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Diff de deux dossiers de skills : un bloc par fichier ajouté, retiré ou modifié.
pub fn files_diff(old: &Files, new: &Files) -> String {
    let mut paths: Vec<&str> = old
        .iter()
        .chain(new.iter())
        .map(|(p, _)| p.as_str())
        .collect();
    paths.sort();
    paths.dedup();
    let find = |f: &'_ Files, p: &str| f.iter().find(|(q, _)| q == p).map(|(_, b)| text(b));
    let mut out = String::new();
    for p in paths {
        let (a, b) = (find(old, p), find(new, p));
        let part = match (&a, &b) {
            (None, Some(n)) => format!("new file: {p}\n{}", unified_diff(p, "", n)),
            (Some(o), None) => format!("deleted file: {p}\n{}", unified_diff(p, o, "")),
            (Some(o), Some(n)) => unified_diff(p, o, n),
            (None, None) => String::new(),
        };
        if !part.is_empty() {
            out.push_str(&part);
            if !part.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    out
}
