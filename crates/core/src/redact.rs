//! Masquage central des secrets.
//!
//! Un seul moteur, appliqué partout où du texte quitte un périmètre de confiance : sorties d'outils
//! (avant le modèle, l'app et la base), journaux, corps d'erreur REST, erreurs de fournisseurs.
//!
//! Deux étages, dans cet ordre :
//! 1. les VALEURS que le serveur connaît (coffre, variables de config, `${SECRET}` résolus) : masquées
//!    exactement, où qu'elles apparaissent, telles quelles ou sérialisées en JSON, la plus longue
//!    d'abord ; une valeur de moins de [`MIN_KNOWN_LEN`] caractères n'est jamais masquée (elle
//!    abîmerait le texte ordinaire) ;
//! 2. les FORMES : clés d'API de fournisseurs courants (préfixe + corps), jetons GitHub / GitLab /
//!    Slack / Google / Stripe…, JWT, en-têtes `Authorization` / `Cookie` / `X-Api-Key`, URL avec
//!    identifiants ou paramètres secrets, blocs de clé privée, affectations `NOM=valeur` /
//!    `"nom": "valeur"` / `--password valeur` dont le NOM désigne un secret, jetons Telegram et
//!    Discord, URL de webhooks, chaînes de connexion.
//!
//! Le moteur est fondé sur la crate `regex` (automates : temps linéaire, aucun retour arrière), et la
//! taille du texte est bornée ([`MAX_REDACT_BYTES`]) : au-delà, le reste est REMPLACÉ par un
//! marqueur (on échoue fermé, jamais en laissant du texte non examiné).
//!
//! Écarts assumés : ce n'est pas un détecteur d'entropie ; un
//! secret de forme inconnue, court, ou coupé par un retour à la ligne n'est pas reconnu par les
//! formes (seules les valeurs connues l'attrapent à coup sûr). Faux positifs possibles : un nom
//! « fort » (`password`, `secret`, `api_key`…) suivi de presque n'importe quoi est masqué.

use std::borrow::Cow;
use std::sync::OnceLock;

use regex::{Captures, Regex};
use serde_json::Value;

/// Ce qui remplace un secret.
pub const MASK: &str = "[REDACTED]";
/// Taille maximale examinée ; le reste d'un texte plus long est remplacé par un marqueur.
pub const MAX_REDACT_BYTES: usize = 4 * 1024 * 1024;
/// Longueur minimale (en caractères) d'une valeur connue pour qu'elle soit masquée exactement.
pub const MIN_KNOWN_LEN: usize = 6;
/// Nombre maximal de valeurs connues prises en compte.
pub const MAX_KNOWN_VALUES: usize = 1024;
/// Profondeur maximale parcourue dans un document JSON.
pub const MAX_JSON_DEPTH: usize = 64;
const TRUNCATION_MARK: &str = "\n[... the rest was withheld: too large to scan for secrets ...]";
const DEPTH_MARK: &str = "[REDACTED: nesting limit]";

struct Patterns {
    pem: Regex,
    pem_open: Regex,
    prefix: Regex,
    jwt: Regex,
    auth_header: Regex,
    bearer: Regex,
    cookie_header: Regex,
    key_header: Regex,
    url_creds: Regex,
    url_bare_token: Regex,
    url_query: Regex,
    assign: Regex,
    flag: Regex,
    flag_list: Regex,
    docker_login: Regex,
    curl_user: Regex,
    telegram: Regex,
    discord: Regex,
    webhook: Regex,
    zero_width: Regex,
    ansi: Regex,
    netrc: Regex,
    pgpass: Regex,
    aws_secret: Regex,
}

/// Préfixes de clés sans ambiguïté (le préfixe est déjà très particulier).
const STRONG_PREFIXES: &str = concat!(
    r"ctx7sk-[A-Za-z0-9_-]{10,}",
    r"|ghp_[A-Za-z0-9]{10,}",
    r"|github_pat_[A-Za-z0-9_]{10,}",
    r"|gh[ousr]_[A-Za-z0-9]{10,}",
    r"|xapp-\d+-[A-Za-z0-9-]{10,}",
    r"|xox[baprs]-[A-Za-z0-9-]{10,}",
    r"|AIza[A-Za-z0-9_-]{30,}",
    r"|GOCSPX-[A-Za-z0-9_-]{8,}",
    r"|ya29\.(?:[a-z]\.)?[A-Za-z0-9_-]{20,}",
    r"|AQ\.[A-Za-z0-9_-]{40,}",
    r"|1//0[A-Za-z0-9_-]{20,}",
    r"|pplx-[A-Za-z0-9]{10,}",
    r"|bb_live_[A-Za-z0-9_-]{10,}",
    r"|gAAAA[A-Za-z0-9_=-]{20,}",
    r"|(?:AKIA|ASIA)[A-Z0-9]{16}",
    r"|(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{10,}",
    r"|SG\.[A-Za-z0-9_-]{10,}(?:\.[A-Za-z0-9_-]{10,})?",
    r"|npm_[A-Za-z0-9]{10,}",
    r"|pypi-[A-Za-z0-9_-]{10,}",
    r"|do[po]_v1_[A-Za-z0-9]{10,}",
    r"|tvly-(?:(?:dev|prod)-)?[A-Za-z0-9]{10,}",
    r"|xai-[A-Za-z0-9]{30,}",
    r"|fw-[A-Za-z0-9]{30,}",
    r"|fpk_[A-Za-z0-9]{30,}",
    r"|ntn_[A-Za-z0-9]{10,}",
    r"|hsk-[A-Za-z0-9]{10,}",
    r"|pk-lf-[A-Za-z0-9-]{8,}",
    r"|gl(?:pat|oas|dt|cbt|ptt|ft|imt|agent|soat|ffct|wt)-[A-Za-z0-9_-]{10,}",
    r"|gl(?:rt|rtr)-[A-Za-z0-9_.-]{10,}",
    r"|GR1348941[A-Za-z0-9_-]{10,}",
    r"|glsa_[A-Za-z0-9]{10,}(?:_[A-Fa-f0-9]{8})?",
    r"|glc_eyJ[A-Za-z0-9+/]{29,}={0,3}",
);

/// Préfixes courts ou courants : le corps doit ressembler à une clé (voir [`weak_body_ok`]).
const WEAK_PREFIXES: &str = concat!(
    r"sk-[A-Za-z0-9_-](?:\.?[A-Za-z0-9_-]){9,}",
    r"|sk_[A-Za-z0-9_]{10,}",
    r"|hf_[A-Za-z0-9]{10,}",
    r"|r8_[A-Za-z0-9]{10,}",
    r"|fc-[A-Za-z0-9]{10,}",
    r"|fal_[A-Za-z0-9_-]{10,}",
    r"|exa_[A-Za-z0-9]{10,}",
    r"|gsk_[A-Za-z0-9]{10,}",
    r"|syt_[A-Za-z0-9]{10,}",
    r"|am_(?:org_)?[A-Za-z0-9]{20,}",
    r"|mem0_[A-Za-z0-9]{10,}",
    r"|brv_[A-Za-z0-9]{10,}",
    r"|retaindb_[A-Za-z0-9]{10,}",
    r"|fw_[A-Za-z0-9]{30,}",
);

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| {
        let re = |s: &str| Regex::new(s).expect("redaction pattern compiles");
        Patterns {
            pem: re(
                r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----",
            ),
            pem_open: re(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----[\s\S]*"),
            prefix: re(&format!(
                r"(^|[^A-Za-z0-9_])({STRONG_PREFIXES}|{WEAK_PREFIXES})"
            )),
            jwt: re(
                r"(^|[^A-Za-z0-9_.-])(eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}(?:\.[A-Za-z0-9_=-]*)?)",
            ),
            auth_header: re(
                r#"(?i)(^|[^A-Za-z0-9_-])((?:proxy-)?authorization["']?\s*[:=]\s*["']?)(?:((?:bearer|basic|token|digest|apikey|api-key|negotiate)[ \t]+)([^\s"',;]{6,})|([^\s"',;]{20,}))"#,
            ),
            bearer: re(r"(?i)(^|[^A-Za-z0-9_])(bearer[ \t]+)([A-Za-z0-9._~+/=-]{20,})"),
            cookie_header: re(
                r#"(?i)(^|[^A-Za-z0-9_-])((?:set-)?cookie["']?\s*[:=]\s*["']?)((?:\\.|[^"'\\\r\n])+)"#,
            ),
            key_header: re(
                r#"(?i)(^|[^A-Za-z0-9_-])((?:x-api-key|api-key|x-auth-token|x-access-token|x-secret|x-token|x-goog-api-key)["']?\s*[:=]\s*["']?)((?:\\.|[^\s"'\\,;])+)"#,
            ),
            url_creds: re(
                r#"(?i)(\b[a-z][a-z0-9+.-]{1,20}://)([^\s/:@"'<>]*):([^\s/@"'<>]+)@"#,
            ),
            url_bare_token: re(r#"(?i)(\b[a-z][a-z0-9+.-]{1,20}://)([A-Za-z0-9_~.%-]{20,})@"#),
            url_query: re(
                r#"(?i)([?&](?:access_token|refresh_token|id_token|token|api_key|apikey|client_secret|password|passwd|secret|sig|signature|x-amz-signature|x-goog-signature|x-amz-security-token|key|usertoken|auth|jwt)=)([^&\s"'#<>]+)"#,
            ),
            assign: re(
                r#"(?i)([A-Za-z_][A-Za-z0-9_.\-]*)(["']?)([ \t]*[:=][ \t]*)(?:"((?:\\.|[^"\\\n]){0,512})"?|'([^'\n]{0,512})'?|([^\s"';&]+))"#,
            ),
            flag: re(
                r#"(?i)(^|[\s,(\[=;|&])(--?(?:password|passwd|passphrase|pass|token|api[-_]?key|apikey|client[-_]?secret|access[-_]?key|account[-_]?key|auth[-_]?token|session[-_]?token|secret|bearer|credential)s?)(\s*=\s*|\s+)("[^"\n]{1,512}"|'[^'\n]{1,512}'|[^\s"']+)"#,
            ),
            // The argument-list form: `['tool', '--api-key', 'VALUE']`, `["--password", "VALUE"]`.
            flag_list: re(
                r#"(?i)(["'])(--?(?:password|passwd|passphrase|pass|token|api[-_]?key|apikey|client[-_]?secret|access[-_]?key|account[-_]?key|auth[-_]?token|session[-_]?token|secret|bearer|credential)s?)(["']\s*,\s*["'])([^"'\n]{1,512})(["'])"#,
            ),
            docker_login: re(
                r#"(?i)(\b(?:docker|podman|nerdctl)\s+login\b[^\n;|&]*?\s-p\s*)("[^"\n]{1,512}"|'[^'\n]{1,512}'|\S+)"#,
            ),
            curl_user: re(r#"(\bcurl\b[^\n|;&]*?\s(?:-u|--user)[ =]+["']?)([^\s:"']+:)([^\s"']+)"#),
            telegram: re(r"(^|[^A-Za-z0-9_])((?:bot)?\d{8,10}:[A-Za-z0-9_-]{35})([^A-Za-z0-9_-]|$)"),
            discord: re(
                r"(^|[^A-Za-z0-9_.-])([MNO][A-Za-z0-9_-]{23,25}\.[A-Za-z0-9_-]{6}\.[A-Za-z0-9_-]{27,})",
            ),
            webhook: re(
                r"(?i)(hooks\.slack\.com/services/)(T[A-Za-z0-9]+/B[A-Za-z0-9]+/[A-Za-z0-9]+)|(discord(?:app)?\.com/api/webhooks/\d+/)([A-Za-z0-9_-]{20,})",
            ),
            zero_width: re("[\u{200B}-\u{200D}\u{2060}\u{FEFF}]"),
            ansi: re(r"\x1b\[[0-9;?]*[ -/]*[@-~]"),
            // `.netrc`: `machine h login u password SECRET` (words, any layout).
            netrc: re(r"(?i)(\bmachine\s+\S+(?:\s+login\s+\S+)?\s+password\s+)((?:\\.|\S)+)"),
            // `.pgpass` / `~/.pgpass`: `host:port:db:user:password` on a line of its own.
            pgpass: re(r"(?m)^([^\s:#]+:(?:\d+|\*):[^\s:]+:[^\s:]+:)(\S+)$"),
            // AWS secret key in a credentials file or an environment, whatever the case.
            aws_secret: re(r#"(?i)(aws_secret_access_key["']?\s*[:=]\s*["']?)([A-Za-z0-9/+=]{20,})"#),
        }
    })
}

/// Un corps de clé à préfixe courant : assez long et mêlant des chiffres, ou très long.
fn weak_body_ok(token: &str) -> bool {
    let body: &str = token.split_once(['-', '_']).map_or(token, |(_, rest)| rest);
    let n = body.chars().count();
    (n >= 16 && body.chars().any(|c| c.is_ascii_digit())) || n >= 32
}

fn is_strong_prefix(token: &str) -> bool {
    // The weak ones are those the strong alternation does not claim.
    static STRONG: OnceLock<Regex> = OnceLock::new();
    STRONG
        .get_or_init(|| Regex::new(&format!("^(?:{STRONG_PREFIXES})$")).expect("compiles"))
        .is_match(token)
}

/// Mots d'un nom : coupé sur les séparateurs et sur les majuscules d'un nom en casse mixte.
fn words(name: &str) -> Vec<String> {
    let mixed = name.chars().any(|c| c.is_ascii_lowercase())
        && name.chars().any(|c| c.is_ascii_uppercase());
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if mixed && c.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        cur.push(c.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Strength {
    /// Le nom dit « secret » : toute valeur non triviale est masquée.
    Strong,
    /// `token`, `key`, `auth`, `pass`, `pw` : seulement une valeur qui ressemble à un identifiant.
    Ambiguous,
}

fn name_strength(name: &str) -> Option<Strength> {
    const STRONG_WORDS: &[&str] = &[
        "password",
        "passwd",
        "passphrase",
        "pass",
        "pw",
        "secret",
        "secrets",
        "credential",
        "credentials",
        "apikey",
        "bearer",
        "accountkey",
        "sharedaccesskey",
        "sharedaccesssignature",
        "privatekey",
        "accesstoken",
        "refreshtoken",
        "authtoken",
        "idtoken",
        "sessiontoken",
        "clientsecret",
        "accesskey",
        "secretkey",
    ];
    const STRONG_PAIRS: &[(&str, &str)] = &[
        ("api", "key"),
        ("private", "key"),
        ("secret", "key"),
        ("access", "key"),
        ("access", "token"),
        ("refresh", "token"),
        ("id", "token"),
        ("auth", "token"),
        ("session", "token"),
        ("client", "secret"),
        ("account", "key"),
        ("signing", "key"),
        ("encryption", "key"),
        ("master", "key"),
        ("bot", "token"),
    ];
    const AMBIGUOUS_WORDS: &[&str] = &["token", "key", "auth", "tokens", "keys"];
    // The last word says what the setting IS: `api_key_env` names a variable, `password_policy` a
    // rule, `token_count` a number; none of them holds a secret.
    const METADATA: &[&str] = &[
        "policy", "file", "path", "dir", "length", "count", "field", "prompt", "hint", "mode",
        "type", "required", "enabled", "header", "name", "url", "env", "var", "backend",
        "provider", "expiry", "ttl", "timeout", "rotation", "less", "label", "help",
    ];
    let w = words(name);
    if w.is_empty() || w.last().is_some_and(|l| METADATA.contains(&l.as_str())) {
        return None;
    }
    let strong_word = |x: &str| STRONG_WORDS.contains(&x);
    if w.iter().any(|x| strong_word(x))
        || w.windows(2)
            .any(|p| STRONG_PAIRS.contains(&(p[0].as_str(), p[1].as_str())))
    {
        return Some(Strength::Strong);
    }
    // `MYTOKEN`, `AUTHSECRET`: an all-caps (or all-lowercase) word that ends with a strong stem.
    if w.iter().any(|x| {
        x.len() > 6
            && ["token", "secret", "password", "passwd", "apikey"]
                .iter()
                .any(|s| x.ends_with(s))
    }) {
        return Some(Strength::Strong);
    }
    if w.iter().any(|x| AMBIGUOUS_WORDS.contains(&x.as_str())) {
        return Some(Strength::Ambiguous);
    }
    None
}

/// Une valeur qui n'est visiblement pas un secret : référence, chemin, valeur déjà masquée…
fn value_is_reference(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    if l.starts_with("[redacted") || l.starts_with("«redacted") {
        return true;
    }
    if l.starts_with("${")
        || l.starts_with("$(")
        || l.starts_with("{{")
        || l.starts_with('<')
        || l.starts_with("os.getenv")
        || l.starts_with("os.environ")
        || l.starts_with("process.env")
        || l.starts_with("$env{")
        || l.starts_with("env(")
        || l.starts_with("getenv")
        || l.starts_with("env.")
    {
        return true;
    }
    // `$VAR`, `$HOME/x`: a complete reference (a secret that merely starts with `$` has other
    // characters, as in an argon2 digest `$argon2id$v=19$...`).
    if let Some(rest) = l.strip_prefix('$') {
        let ident: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        // Password hashes also start with `$` (`$argon2id$…`, `$2b$…`, `$6$…`): not references.
        let hash = ident.chars().all(|c| c.is_ascii_digit())
            || [
                "argon", "pbkdf2", "scrypt", "bcrypt", "sha", "md5", "apr1", "y",
            ]
            .iter()
            .any(|h| ident.starts_with(h));
        if !ident.is_empty() && !hash {
            return true;
        }
    }
    const ROOTS: &[&str] = &[
        "/home/", "/etc", "/usr", "/var/", "/opt", "/run/", "/tmp", "/root", "/srv", "/mnt",
        "/dev/", "/proc", "/bin", "/lib", "/users/", "/library", "~/", "./", "../", "/nix",
        "/snap",
    ];
    ROOTS.iter().any(|r| l.starts_with(r))
}

/// Une valeur marquée « à remplacer » ou trop banale pour être un secret.
fn value_is_placeholder(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    matches!(
        l.as_str(),
        "" | "null"
            | "none"
            | "nil"
            | "true"
            | "false"
            | "yes"
            | "no"
            | "changeme"
            | "change-me"
            | "placeholder"
            | "example"
            | "your_api_key"
            | "your-api-key"
            | "xxx"
            | "xxxx"
            | "..."
            | "***"
            | "****"
            | "string"
            | "required"
            | "optional"
            | "undefined"
    ) || v
        .chars()
        .all(|c| matches!(c, '*' | 'x' | 'X' | '.' | '•' | '-' | '_'))
}

fn credential_shaped(v: &str) -> bool {
    let n = v.chars().count();
    if n < 16 {
        return false;
    }
    let classes = [
        v.chars().any(|c| c.is_ascii_lowercase()),
        v.chars().any(|c| c.is_ascii_uppercase()),
        v.chars().any(|c| c.is_ascii_digit()),
        v.chars().any(|c| !c.is_ascii_alphanumeric()),
    ];
    classes.iter().filter(|b| **b).count() >= 2
}

fn assignment_value_secret(strength: Strength, value: &str, quoted: bool, spaced_eq: bool) -> bool {
    if value_is_reference(value) || value_is_placeholder(value) {
        return false;
    }
    // Source code: `token = get_token()`, `password = other.field`.
    if value.contains('(') || (spaced_eq && !quoted) {
        return false;
    }
    match strength {
        Strength::Strong => true,
        Strength::Ambiguous => credential_shaped(value),
    }
}

fn mask_assignments(text: &str) -> Cow<'_, str> {
    patterns().assign.replace_all(text, |c: &Captures| {
        let whole = c.get(0).map_or("", |m| m.as_str());
        let (name, close_q, sep) = (&c[1], &c[2], &c[3]);
        // A bare value does not own the punctuation that closes the structure around it.
        let (quote, value, tail) = match (c.get(4), c.get(5), c.get(6)) {
            (Some(v), _, _) => ("\"", v.as_str(), ""),
            (_, Some(v), _) => ("'", v.as_str(), ""),
            (_, _, Some(v)) => {
                let core = v.as_str().trim_end_matches([',', '}', ']', ')']);
                ("", core, &v.as_str()[core.len()..])
            }
            _ => return whole.to_owned(),
        };
        let Some(strength) = name_strength(name) else {
            return whole.to_owned();
        };
        let spaced_eq = sep.contains('=') && sep.starts_with([' ', '\t']);
        if !assignment_value_secret(strength, value, !quote.is_empty(), spaced_eq) {
            return whole.to_owned();
        }
        format!("{name}{close_q}{sep}{quote}{MASK}{quote}{tail}")
    })
}

/// `$NAME`, `${NAME}`, `$(cmd)` or `$1` and nothing else: a pointer to a secret, not the secret. A
/// value that starts like a reference but carries literal bytes after it (`${X}hunter2`) is not one.
fn is_pure_reference(value: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"^\$(?:\{[A-Za-z_][A-Za-z0-9_]*(?::?[-=+?][^}]*)?\}|[A-Za-z_][A-Za-z0-9_]*|\([^)]*\)|\d)$")
            .expect("compiles")
    })
    .is_match(value)
}

fn mask_flags(text: &str) -> Cow<'_, str> {
    let listed = patterns().flag_list.replace_all(text, |c: &Captures| {
        let value = &c[4];
        if value.starts_with('-')
            || is_pure_reference(value)
            || value.chars().all(|ch| ch.is_ascii_digit())
        {
            return c[0].to_owned();
        }
        format!("{}{}{}{MASK}{}", &c[1], &c[2], &c[3], &c[5])
    });
    let text: &str = &listed;
    let masked = patterns().flag.replace_all(text, |c: &Captures| {
        let whole = c.get(0).map_or("", |m| m.as_str());
        let value = c[4].trim_matches(['"', '\'']);
        if value.starts_with('-')
            || is_pure_reference(value)
            || value.chars().all(|ch| ch.is_ascii_digit())
            || value.to_ascii_lowercase().starts_with("[redacted")
        {
            return whole.to_owned();
        }
        format!("{}{}{}{MASK}", &c[1], &c[2], &c[3])
    });
    Cow::Owned(masked.into_owned())
}

/// Le texte sans les secrets que les FORMES reconnaissent (pas de valeurs connues).
pub fn redact_patterns(text: &str) -> String {
    let (text, tail) = bound(text);
    let p = patterns();
    let mut s: Cow<'_, str> = Cow::Borrowed(text);
    // Invisible characters and terminal escapes split a token to hide it from a matcher.
    if s.chars().any(|c| {
        matches!(
            c,
            '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{1b}'
        )
    }) {
        let a = p.zero_width.replace_all(&s, "").into_owned();
        s = Cow::Owned(p.ansi.replace_all(&a, "").into_owned());
    }
    // Private keys first: their body would otherwise be read as ordinary text.
    s = Cow::Owned(p.pem.replace_all(&s, MASK).into_owned());
    s = Cow::Owned(p.pem_open.replace_all(&s, MASK).into_owned());
    s = Cow::Owned(
        p.prefix
            .replace_all(&s, |c: &Captures| {
                let tok = &c[2];
                if is_strong_prefix(tok) || weak_body_ok(tok) {
                    // A dotted token family (`glrt-…`) can swallow the full stop that ends a sentence.
                    let dots = tok.len() - tok.trim_end_matches('.').len();
                    format!("{}{MASK}{}", &c[1], ".".repeat(dots))
                } else {
                    c[0].to_owned()
                }
            })
            .into_owned(),
    );
    s = Cow::Owned(
        p.jwt
            .replace_all(&s, |c: &Captures| format!("{}{MASK}", &c[1]))
            .into_owned(),
    );
    s = Cow::Owned(
        p.auth_header
            .replace_all(&s, |c: &Captures| {
                let value = c.get(4).or_else(|| c.get(5)).map_or("", |m| m.as_str());
                if value.to_ascii_lowercase().starts_with("[redacted") || is_pure_reference(value) {
                    return c[0].to_owned();
                }
                format!(
                    "{}{}{}{MASK}",
                    &c[1],
                    &c[2],
                    c.get(3).map_or("", |m| m.as_str())
                )
            })
            .into_owned(),
    );
    s = Cow::Owned(
        p.bearer
            .replace_all(&s, |c: &Captures| format!("{}{}{MASK}", &c[1], &c[2]))
            .into_owned(),
    );
    for (re, cookie) in [(&p.cookie_header, true), (&p.key_header, false)] {
        s = Cow::Owned(
            re.replace_all(&s, |c: &Captures| {
                let v = &c[3];
                // `the cookie: is a browser feature` is prose: a cookie header carries `name=value`
                // pairs or one long opaque token.
                let looks_like_header = if cookie {
                    v.len() >= 8 && (v.contains('=') || (v.len() >= 16 && !v.contains(' ')))
                } else {
                    v.len() >= 6
                };
                if !looks_like_header || v.to_ascii_lowercase().starts_with("[redacted") {
                    return c[0].to_owned();
                }
                format!("{}{}{MASK}", &c[1], &c[2])
            })
            .into_owned(),
        );
    }
    s = Cow::Owned(
        p.url_creds
            .replace_all(&s, |c: &Captures| {
                if c[3].to_ascii_lowercase().starts_with("[redacted") {
                    return c[0].to_owned();
                }
                format!("{}{}:{MASK}@", &c[1], &c[2])
            })
            .into_owned(),
    );
    s = Cow::Owned(
        p.url_bare_token
            .replace_all(&s, |c: &Captures| {
                // `ssh://deployment-account-name@host` is a user name: a token mixes letters and digits.
                let tok = &c[2];
                if tok.chars().any(|ch| ch.is_ascii_digit())
                    && tok.chars().any(|ch| ch.is_ascii_alphabetic())
                {
                    format!("{}{MASK}@", &c[1])
                } else {
                    c[0].to_owned()
                }
            })
            .into_owned(),
    );
    s = Cow::Owned(
        p.url_query
            .replace_all(&s, |c: &Captures| {
                let v = &c[2];
                // A bare `key=` or `auth=` is common and short; credentials are longer.
                let name = c[1]
                    .trim_start_matches(['?', '&'])
                    .trim_end_matches('=')
                    .to_ascii_lowercase();
                if (name == "key" || name == "auth") && v.len() < 16
                    || v.to_ascii_lowercase().starts_with("[redacted")
                {
                    return c[0].to_owned();
                }
                format!("{}{MASK}", &c[1])
            })
            .into_owned(),
    );
    s = Cow::Owned(
        p.telegram
            .replace_all(&s, |c: &Captures| format!("{}{MASK}{}", &c[1], &c[3]))
            .into_owned(),
    );
    s = Cow::Owned(
        p.discord
            .replace_all(&s, |c: &Captures| format!("{}{MASK}", &c[1]))
            .into_owned(),
    );
    s = Cow::Owned(
        p.webhook
            .replace_all(&s, |c: &Captures| match (c.get(1), c.get(3)) {
                (Some(h), _) => format!("{}{MASK}", h.as_str()),
                (_, Some(h)) => format!("{}{MASK}", h.as_str()),
                _ => c[0].to_owned(),
            })
            .into_owned(),
    );
    s = Cow::Owned(
        p.docker_login
            .replace_all(&s, |c: &Captures| format!("{}{MASK}", &c[1]))
            .into_owned(),
    );
    s = Cow::Owned(
        p.curl_user
            .replace_all(&s, |c: &Captures| format!("{}{}{MASK}", &c[1], &c[2]))
            .into_owned(),
    );
    for re in [&p.netrc, &p.pgpass, &p.aws_secret] {
        s = Cow::Owned(
            re.replace_all(&s, |c: &Captures| format!("{}{MASK}", &c[1]))
                .into_owned(),
        );
    }
    s = Cow::Owned(mask_flags(&s).into_owned());
    s = Cow::Owned(mask_assignments(&s).into_owned());
    let mut out = s.into_owned();
    out.push_str(tail);
    out
}

/// Borne la taille : `(texte examiné, marqueur ajouté à la fin quand le reste est écarté)`.
fn bound(text: &str) -> (&str, &'static str) {
    if text.len() <= MAX_REDACT_BYTES {
        return (text, "");
    }
    let mut end = MAX_REDACT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], TRUNCATION_MARK)
}

/// Remplace chaque occurrence exacte des valeurs connues (la plus longue d'abord), telles quelles
/// et sérialisées en JSON. Une valeur trop courte est ignorée.
pub fn redact_known(text: &str, known: &[String]) -> String {
    let mut values: Vec<&str> = known
        .iter()
        .map(String::as_str)
        .filter(|v| v.chars().count() >= MIN_KNOWN_LEN)
        .take(MAX_KNOWN_VALUES)
        .collect();
    values.sort_by_key(|v| std::cmp::Reverse(v.len()));
    values.dedup();
    let mut out = text.to_owned();
    for v in values {
        if out.contains(v) {
            out = out.replace(v, MASK);
        }
        // A value inside a JSON string: quotes, backslashes and newlines are escaped.
        if let Ok(j) = serde_json::to_string(v) {
            let inner = &j[1..j.len() - 1];
            if inner != v && out.contains(inner) {
                out = out.replace(inner, MASK);
            }
        }
    }
    out
}

/// Valeurs connues, puis formes. C'est le masquage complet d'un texte.
pub fn redact_with(text: &str, known: &[String]) -> String {
    let (text, tail) = bound(text);
    let mut out = redact_patterns(&redact_known(text, known));
    out.push_str(tail);
    out
}

/// Masque les formes (aucune valeur connue).
pub fn redact(text: &str) -> String {
    redact_patterns(text)
}

/// Un document JSON dont toutes les chaînes passent par `mask` ; une valeur sous une clé au nom de
/// secret (`"api_key": "x"`) est masquée en entier. Profondeur bornée par [`MAX_JSON_DEPTH`].
pub fn redact_json_with(v: &Value, mask: &dyn Fn(&str) -> String) -> Value {
    fn walk(v: &Value, mask: &dyn Fn(&str) -> String, depth: usize, secret_key: bool) -> Value {
        if depth > MAX_JSON_DEPTH {
            return Value::String(DEPTH_MARK.into());
        }
        match v {
            Value::String(s)
                if secret_key && !value_is_reference(s) && !value_is_placeholder(s) =>
            {
                Value::String(MASK.into())
            }
            Value::String(s) => Value::String(mask(s)),
            Value::Array(a) => Value::Array(
                a.iter()
                    .map(|x| walk(x, mask, depth + 1, secret_key))
                    .collect(),
            ),
            Value::Object(m) => Value::Object(
                m.iter()
                    .map(|(k, x)| {
                        let strong = name_strength(k) == Some(Strength::Strong);
                        (k.clone(), walk(x, mask, depth + 1, strong))
                    })
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    walk(v, mask, 0, false)
}

/// [`redact_json_with`] avec le masquage complet ([`redact_with`]).
pub fn redact_json(v: &Value, known: &[String]) -> Value {
    redact_json_with(v, &|s| redact_with(s, known))
}

/// Une fonction de masquage partageable : c'est ce que reçoivent la boucle d'agent et le journal.
pub type RedactFn = std::sync::Arc<dyn Fn(&str) -> String + Send + Sync>;
