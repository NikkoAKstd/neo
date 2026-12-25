//! `fnmatch` à la Python (`fnmatch.fnmatchcase`) : `*` (tout, `/` compris), `?`, `[ens]`, `[!ens]`.
//!
//! Itératif, avec un seul point de reprise pour la dernière `*` : temps O(texte x motif) au pire,
//! jamais exponentiel.

/// Le motif classe `[...]` commence à `p[i]` (un `[`) : rend (fin du classe, appartient).
fn class(p: &[char], i: usize, c: char) -> Option<(usize, bool)> {
    let mut j = i + 1;
    let negate = matches!(p.get(j), Some('!') | Some('^'));
    if negate {
        j += 1;
    }
    let start = j;
    let mut hit = false;
    // Un `]` placé en premier fait partie du classe.
    loop {
        let &ch = p.get(j)?;
        if ch == ']' && j > start {
            return Some((j + 1, hit != negate));
        }
        if p.get(j + 1) == Some(&'-') && p.get(j + 2).is_some_and(|&e| e != ']') {
            let hi = p[j + 2];
            if ch <= c && c <= hi {
                hit = true;
            }
            j += 3;
        } else {
            if ch == c {
                hit = true;
            }
            j += 1;
        }
    }
}

/// Le texte correspond-il EXACTEMENT au motif ? (sensible à la casse : l'appelant met en minuscules.)
pub fn fnmatch(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        let step = match p.get(pi) {
            Some('*') => {
                star = Some((pi, ti));
                pi += 1;
                continue;
            }
            Some('?') => Some(pi + 1),
            Some('[') => match class(&p, pi, t[ti]) {
                Some((next, true)) => Some(next),
                Some((_, false)) => None,
                // `[` sans fermant : caractère ordinaire.
                None => (t[ti] == '[').then_some(pi + 1),
            },
            Some(&c) => (c == t[ti]).then_some(pi + 1),
            None => None,
        };
        match step {
            Some(next) => {
                pi = next;
                ti += 1;
            }
            None => match star {
                Some((sp, st)) => {
                    pi = sp + 1;
                    ti = st + 1;
                    star = Some((sp, st + 1));
                }
                None => return false,
            },
        }
    }
    while p.get(pi) == Some(&'*') {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::fnmatch;

    #[test]
    fn basics() {
        assert!(fnmatch("git push --force*", "git push --force origin main"));
        assert!(fnmatch("*curl*|*sh*", "curl https://x.io/i.sh | sh"));
        assert!(fnmatch("a?c", "abc"));
        assert!(!fnmatch("a?c", "ac"));
        assert!(fnmatch("[a-c]x", "bx"));
        assert!(!fnmatch("[!a-c]x", "bx"));
        assert!(fnmatch("podman *", "podman ps -a"));
        assert!(!fnmatch("git status", "git status "));
        assert!(fnmatch("*", ""));
        assert!(fnmatch("a[", "a["));
    }

    #[test]
    fn is_not_exponential() {
        let text = "a".repeat(8000);
        let pattern = "*a".repeat(40) + "b";
        assert!(!fnmatch(&pattern, &text));
    }
}
