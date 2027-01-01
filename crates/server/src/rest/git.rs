//! `/api/git/*` et `/api/fs/git-root` : l'onglet Git de hermex (statut, changements, diffs, mise en
//! index, commit, branches), avec les formes de `hermes_cli/web_routers/git.py` de l'upstream.
//!
//! Le serveur ne voit aucun dossier de l'hôte : chaque commande `git` passe par l'outil
//! `shell_exec` du démon, dans la racine déclarée (`tools.roots`) que désigne le paramètre `path`
//! (`/host/<nom>[/rel]` ou `@nom[/rel]`) — donc avec son confinement, son mode `ro`, ses limites de
//! temps et de mémoire, et SANS réseau (`net: deny`). Un `path` qui ne désigne pas une racine
//! servie se lit comme « pas un dépôt » (listes vides), jamais comme une erreur.
//!
//! Garde-fous, parce que la commande est écrite par le serveur et non par un modèle :
//! - la sous-commande est toujours une constante ; seuls des chemins (`:(literal)…`, relatifs, sans
//!   `..`), des noms de branche nettoyés et des références `[A-Za-z0-9._/@^~{}-]` venus du client
//!   entrent dans la commande, chacun entre guillemets simples ;
//! - hooks, fsmonitor, pager, éditeur, aide aux identifiants, diff externe et filtres de texte
//!   sont neutralisés (`-c …`, `--no-ext-diff --no-textconv`), la configuration globale et système
//!   ignorées, aucune invite possible ;
//! - jamais de `push` (aucun identifiant côté démon) ni de `fetch`/`pull`, ni de `revert` de tout
//!   l'arbre : ces routes répondent 400 avec un texte fixe.
//!
//! Écarts assumés : pas de chemins réels dans les réponses (`worktreePath` n'est rendu que sous une
//! racine, en forme `/host/…`) ; `added` du statut compact ignore les fichiers non suivis ; le
//! contexte de message de commit n'exclut aucun fichier sensible ; sans identité git connue du
//! démon, un commit est signé `Neo <neo@localhost>`.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_core::netpolicy::{NetMode, NetSettings};
use neo_tools::client::ToolError;
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::fs::{authed, client, detail, done, split_root, uuid_like};
use super::{Params, RestError};
use crate::app::AppState;

/// Session des appels qui ne touchent qu'une racine (la même que `/api/fs`).
const ROOT_SESSION: &str = "fs-host";
const CALL_TIMEOUT_S: u64 = 30;
/// Sortie la plus longue d'un appel (un diff ; hermex refuse d'afficher plus de 512 Kio).
const OUTPUT_MAX: usize = 2 * 1024 * 1024;
const FILES_MAX: usize = 200;
const UNTRACKED_COUNT_MAX: usize = 100;
const COMMIT_CONTEXT_MAX_CHARS: usize = 120_000;
const COMMIT_CONTEXT_UNTRACKED_MAX: usize = 80;
const MESSAGE_MAX: usize = 10_000;
/// Ligne qui sépare les sections de la sortie d'un script ; aucune ligne de git ne commence ainsi.
const SEC: &str = "#%#%";

/// Environnement et configuration de chaque commande (voir l'en-tête du module).
const ENV: &str =
    "export GIT_TERMINAL_PROMPT=0 GIT_OPTIONAL_LOCKS=0 GIT_PAGER=cat GIT_EDITOR=true \
GIT_ASKPASS=/bin/false SSH_ASKPASS=/bin/false GCM_INTERACTIVE=Never GIT_CONFIG_NOSYSTEM=1\n\
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_COMMON_DIR GIT_SSH_COMMAND\n";
const CFG: &str = "-c core.hooksPath=/dev/null -c core.fsmonitor=false -c core.quotepath=off \
-c core.pager=cat -c core.editor=true -c credential.helper= -c protocol.ext.allow=never \
-c commit.gpgsign=false -c safe.directory=*";

/// Branche par défaut du dépôt (`main`, `master`…), pour `defaultBranch` du statut.
const DEFAULT_NAME: &str = "d=$(g rev-parse --abbrev-ref origin/HEAD 2>/dev/null)\n\
if [ -n \"$d\" ] && [ \"$d\" != origin/HEAD ]; then echo \"${d#*/}\"; else \
for r in refs/heads/main refs/heads/master refs/remotes/origin/main refs/remotes/origin/master; do \
if g rev-parse --verify --quiet \"$r\" >/dev/null 2>&1; then echo \"${r##*/}\"; break; fi; done; fi\n";
/// Branche par défaut pour le sélecteur de branches (celle d'`origin`, sinon la configurée).
const DEFAULT_BRANCH: &str =
    "d=$(g symbolic-ref --quiet --short refs/remotes/origin/HEAD 2>/dev/null)\n\
d=${d#origin/}\n\
if [ -z \"$d\" ]; then d=$(g config --get init.defaultBranch 2>/dev/null); fi\n\
if [ -z \"$d\" ]; then for b in main master; do \
if g show-ref --verify --quiet refs/heads/$b; then d=$b; break; fi; done; fi\n\
echo \"$d\"\n";
/// Base de « toutes les modifications de la branche » : le merge-base avec la branche par défaut.
const BRANCH_BASE: &str = "h=$(g rev-parse --abbrev-ref origin/HEAD 2>/dev/null)\n\
base=\n\
for ref in $h origin/main origin/master main master; do \
b=$(g merge-base HEAD \"$ref\" 2>/dev/null); if [ -n \"$b\" ]; then base=$b; break; fi; done\n";

// ------------------------------------------------------------------ commande

pub(crate) fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn sec(name: &str) -> String {
    format!("echo '{SEC} {name}'\n")
}

pub(crate) fn script(body: &str) -> String {
    format!("{ENV}g() {{ git {CFG} \"$@\"; }}\n{body}")
}

/// La racine (et le dossier dedans) que désigne un `path`.
struct Repo {
    name: String,
    segs: Vec<String>,
    /// Forme `/host/<nom>` (sinon `@nom`) : celle que le client a utilisée.
    alias: bool,
}

impl Repo {
    fn cwd(&self) -> String {
        neo_core::roots::virtual_path(&self.name, &self.segs.join("/"))
    }

    fn shown(&self, segs: &[String]) -> String {
        let rel = segs.join("/");
        match (self.alias, rel.is_empty()) {
            (true, true) => format!("{}/{}", neo_core::roots::HOST_ALIAS, self.name),
            (true, false) => format!("{}/{}/{rel}", neo_core::roots::HOST_ALIAS, self.name),
            (false, _) => neo_core::roots::virtual_path(&self.name, &rel),
        }
    }
}

/// Le dossier d'un `path` : `/host/<nom>[/rel]`, `@nom[/rel]` ou le chemin réel d'une racine
/// déclarée (ou d'un dossier dessous), tel qu'hermex le range dans un projet. Une racine que le
/// démon ne sert pas, ou tout autre chemin : `None`.
async fn repo(app: &AppState, raw: &str) -> Result<Option<Repo>, RestError> {
    if let Some(c) = &app.sessions.tools {
        app.sessions.roots.refresh_if_stale(c).await;
    }
    let (name, segs, alias) = match split_root(raw)? {
        Some(found) => found,
        // Un chemin réel : la réponse reprend alors la forme `/host/…`, jamais le chemin réel.
        None => match app
            .sessions
            .roots
            .designate(raw.trim())
            .map(|v| split_root(&v))
        {
            Some(Ok(Some((name, segs, _)))) => (name, segs, true),
            _ => return Ok(None),
        },
    };
    if !app
        .sessions
        .roots
        .effective()
        .iter()
        .any(|e| e.name == name)
    {
        return Ok(None);
    }
    Ok(Some(Repo { name, segs, alias }))
}

/// Ce que la commande a rendu.
enum Out {
    Ok(String),
    /// Sortie (texte d'erreur de git) d'une commande qui a échoué ou qui n'a pas pu démarrer
    /// (dossier absent…).
    Failed(String),
}

/// Sépare le pied `[exit code N]` que le démon ajoute à la sortie d'une commande.
pub(crate) fn split_footer(content: &str) -> (&str, Option<i32>) {
    let Some(i) = content.rfind("[exit code ") else {
        return (content, None);
    };
    if i > 0 && !content[..i].ends_with('\n') {
        return (content, None);
    }
    let code = content[i + "[exit code ".len()..]
        .split(']')
        .next()
        .and_then(|n| n.trim().parse().ok());
    (&content[..i], code)
}

async fn sh(app: &AppState, repo: &Repo, body: &str) -> Result<Out, RestError> {
    let mut args = json!({
        "command": script(body),
        "cwd": repo.cwd(),
        "timeout_s": CALL_TIMEOUT_S,
    });
    // Du git local : jamais de réseau.
    neo_tools::proxy::net_arg(
        &mut args,
        &NetSettings {
            mode: NetMode::Deny,
            allow: Vec::new(),
            ..Default::default()
        },
    );
    let (tx, _rx) = mpsc::channel(1);
    let result = client(app)?
        .exec(
            ROOT_SESSION,
            &format!("git-{}", uuid_like()),
            "shell_exec",
            args,
            Limits {
                timeout_s: CALL_TIMEOUT_S + 2,
                max_output: OUTPUT_MAX,
            },
            tx,
        )
        .await;
    match result {
        Ok(o) => {
            let (text, code) = split_footer(&o.content);
            Ok(match code {
                Some(c) if c != 0 => Out::Failed(text.to_owned()),
                _ => Out::Ok(text.to_owned()),
            })
        }
        Err(ToolError::Failed(msg)) => Ok(Out::Failed(crate::code::workspace::plainly(
            split_footer(&msg).0,
        ))),
        Err(_) => Err(detail(
            StatusCode::SERVICE_UNAVAILABLE,
            "The git service is unavailable",
        )),
    }
}

/// Une commande qui doit réussir : l'échec devient un 400 portant le texte de git.
async fn write(app: &AppState, repo: &Repo, body: &str) -> Result<String, RestError> {
    match sh(app, repo, body).await? {
        Out::Ok(t) => Ok(t),
        Out::Failed(m) => {
            let m = m.trim();
            let tail: String = m
                .chars()
                .rev()
                .take(400)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            Err(detail(
                StatusCode::BAD_REQUEST,
                if tail.is_empty() {
                    "git operation failed"
                } else {
                    &tail
                },
            ))
        }
    }
}

/// Les sections `#%#% NOM` d'une sortie.
fn sections(text: &str) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    let mut current: Option<String> = None;
    for line in text.split_inclusive('\n') {
        if let Some(name) = line
            .strip_prefix(SEC)
            .and_then(|r| r.strip_prefix(' '))
            .map(str::trim_end)
        {
            current = Some(name.to_owned());
            out.entry(name.to_owned()).or_default();
        } else if let Some(c) = &current {
            out.entry(c.clone()).or_default().push_str(line);
        }
    }
    out
}

fn section<'a>(s: &'a HashMap<String, String>, name: &str) -> &'a str {
    s.get(name).map_or("", String::as_str)
}

// ------------------------------------------------------------------ analyse

/// `"a\tb"` (chemin cité par git) -> `(texte décodé, reste après le guillemet fermant)`.
fn take_quoted(s: &str) -> Option<(String, &str)> {
    let inner = s.strip_prefix('"')?;
    let mut bytes: Vec<u8> = Vec::new();
    let mut it = inner.char_indices();
    while let Some((i, c)) = it.next() {
        match c {
            '"' => {
                return Some((
                    String::from_utf8_lossy(&bytes).into_owned(),
                    &inner[i + 1..],
                ))
            }
            '\\' => {
                let Some((_, e)) = it.next() else { break };
                match e {
                    'a' => bytes.push(7),
                    'b' => bytes.push(8),
                    't' => bytes.push(b'\t'),
                    'n' => bytes.push(b'\n'),
                    'v' => bytes.push(11),
                    'f' => bytes.push(12),
                    'r' => bytes.push(b'\r'),
                    '0'..='7' => {
                        let mut n = e.to_digit(8).unwrap_or(0);
                        for _ in 0..2 {
                            if let Some(d) = it.clone().next().and_then(|(_, c)| c.to_digit(8)) {
                                n = n * 8 + d;
                                it.next();
                            }
                        }
                        bytes.push((n & 0xff) as u8);
                    }
                    other => {
                        let mut buf = [0u8; 4];
                        bytes.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
                    }
                }
            }
            other => {
                let mut buf = [0u8; 4];
                bytes.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    None
}

fn unquote(s: &str) -> String {
    take_quoted(s).map_or_else(|| s.to_owned(), |(t, _)| t)
}

/// `chemin[\tancien chemin]` d'une ligne de renommage : le nouveau chemin.
fn path_of_pair(s: &str) -> String {
    match take_quoted(s) {
        Some((p, _)) => p,
        None => s.split('\t').next().unwrap_or("").to_owned(),
    }
}

/// `old => new` et `dir/{old => new}/f` -> le NOUVEAU chemin.
fn resolve_rename(raw: &str) -> String {
    let path = raw.trim();
    if !path.contains(" => ") {
        return path.to_owned();
    }
    if let Some((head, tail)) = path.split_once('{') {
        if let Some((inner, suffix)) = tail.split_once('}') {
            let to = inner.split_once(" => ").map_or("", |(_, t)| t);
            return format!("{head}{to}{suffix}").replace("//", "/");
        }
    }
    path.rsplit(" => ").next().unwrap_or(path).trim().to_owned()
}

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    tag: char,
    xy: String,
    path: String,
}

impl Entry {
    fn x(&self) -> char {
        self.xy.chars().next().unwrap_or('.')
    }
    fn y(&self) -> char {
        self.xy.chars().nth(1).unwrap_or('.')
    }
    fn tracked(&self) -> bool {
        matches!(self.tag, '1' | '2')
    }
    fn staged(&self) -> bool {
        self.tracked() && !matches!(self.x(), '.' | '?')
    }
    fn unstaged(&self) -> bool {
        self.tag == '?' || (self.tracked() && !matches!(self.y(), '.' | '?'))
    }
    fn untracked(&self) -> bool {
        self.tag == '?'
    }
    fn conflicted(&self) -> bool {
        self.tag == 'u'
    }
    fn letter(&self) -> String {
        if matches!(self.tag, '?' | 'u') {
            return self.tag.to_ascii_uppercase().to_string();
        }
        let code = if self.x() == '.' { self.y() } else { self.x() };
        (if code == '.' { 'M' } else { code })
            .to_ascii_uppercase()
            .to_string()
    }
}

#[derive(Debug, Default)]
struct Parsed {
    branch: Option<String>,
    detached: bool,
    ahead: i64,
    behind: i64,
    entries: Vec<Entry>,
}

/// `git status --porcelain=v2 [--branch]` (sans `-z` : les chemins étranges sont cités).
fn parse_status(text: &str) -> Parsed {
    let mut p = Parsed::default();
    for line in text.lines() {
        if let Some(head) = line.strip_prefix("# branch.head ") {
            p.detached = head == "(detached)";
            p.branch = if p.detached {
                None
            } else {
                Some(head.to_owned())
            };
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            for tok in ab.split_whitespace() {
                if let Some(n) = tok.strip_prefix('+') {
                    p.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = tok.strip_prefix('-') {
                    p.behind = n.parse().unwrap_or(0);
                }
            }
        } else if let Some(rest) = line.strip_prefix("? ") {
            p.entries.push(Entry {
                tag: '?',
                xy: "??".into(),
                path: unquote(rest),
            });
        } else if line.starts_with(['1', '2', 'u']) && line.as_bytes().get(1) == Some(&b' ') {
            let tag = line.chars().next().unwrap_or('1');
            let fields = match tag {
                '1' => 9,
                '2' => 10,
                _ => 11,
            };
            let parts: Vec<&str> = line.splitn(fields, ' ').collect();
            if parts.len() == fields {
                let raw = parts[fields - 1];
                let path = if tag == '2' {
                    resolve_rename(&path_of_pair(raw))
                } else {
                    unquote(raw)
                };
                p.entries.push(Entry {
                    tag,
                    xy: parts[1].to_owned(),
                    path,
                });
            }
        }
    }
    p
}

/// `git diff --numstat` -> `chemin -> (ajouts, retraits)` ; un binaire (`-`) compte 0.
fn parse_numstat(text: &str) -> HashMap<String, (i64, i64)> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let mut it = line.splitn(3, '\t');
        let (Some(a), Some(r), Some(path)) = (it.next(), it.next(), it.next()) else {
            continue;
        };
        let n = |s: &str| if s == "-" { 0 } else { s.parse().unwrap_or(0) };
        let path = if path.starts_with('"') {
            unquote(path)
        } else {
            path.to_owned()
        };
        out.insert(resolve_rename(&path), (n(a), n(r)));
    }
    out
}

/// Nom de branche tel que l'upstream le réécrit (`_sanitize_branch`).
fn sanitize_branch(name: &str) -> String {
    let mut s = String::new();
    let mut ws = false;
    for c in name.chars() {
        if c.is_whitespace() {
            ws = true;
            continue;
        }
        if ws {
            s.push('-');
            ws = false;
        }
        if c.is_alphanumeric() || matches!(c, '_' | '.' | '/' | '-') {
            s.push(c);
        }
    }
    if ws {
        s.push('-');
    }
    let collapse = |s: String, c: char| {
        let mut out = String::new();
        let mut prev = false;
        for ch in s.chars() {
            if ch == c {
                if !prev {
                    out.push(ch);
                }
                prev = true;
            } else {
                out.push(ch);
                prev = false;
            }
        }
        out
    };
    let s = collapse(collapse(collapse(s, '-'), '/'), '.');
    s.trim_matches(['-', '.', '/']).to_owned()
}

/// Une référence que le client peut nommer (`HEAD`, un sha, `origin/main`, `HEAD~1`).
fn valid_ref(r: &str) -> bool {
    !r.is_empty()
        && r.len() <= 200
        && !r.starts_with('-')
        && r.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '.' | '_' | '/' | '@' | '^' | '~' | '{' | '}' | '-')
        })
}

/// Le chemin relatif d'un fichier du dépôt, sous la forme `:(literal)…`. `(spec, chemin simple)`.
fn pathspec(file: &str) -> Result<(String, String), RestError> {
    let f = file.strip_prefix(":(literal)").unwrap_or(file);
    if f.is_empty()
        || f.len() > 1024
        || f.contains('\0')
        || f.starts_with('/')
        || f.starts_with(':')
        || f.split('/').any(|s| s == "..")
    {
        return Err(detail(StatusCode::BAD_REQUEST, "Invalid file path"));
    }
    Ok((format!(":(literal){f}"), f.to_owned()))
}

fn truthy(v: Option<&str>) -> bool {
    matches!(
        v.map(str::to_ascii_lowercase).as_deref(),
        Some("true" | "1" | "yes" | "on")
    )
}

fn path_param(p: &Params) -> Result<&str, RestError> {
    p.get("path")
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "path is required"))
}

fn json_body(body: &Bytes) -> Result<Value, RestError> {
    match serde_json::from_slice::<Value>(body) {
        Ok(v) if v.is_object() => Ok(v),
        _ => Err(detail(StatusCode::BAD_REQUEST, "Invalid JSON body")),
    }
}

fn field<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

/// Le dépôt d'un `path`, ou 404 pour une écriture.
async fn repo_or_404(app: &AppState, raw: &str) -> Result<Repo, RestError> {
    repo(app, raw)
        .await?
        .ok_or_else(|| detail(StatusCode::NOT_FOUND, "Repository not found"))
}

// ------------------------------------------------------------------ lectures

/// `GET /api/fs/git-root?path=` : `{"root": "<chemin du dépôt>"}`, `null` hors dépôt.
pub(super) async fn root(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(root_inner(&app, uri.query()).await)
}

async fn root_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let Some(r) = repo(app, path_param(&p)?).await? else {
        return Ok(json!({"root": null}));
    };
    let body = format!(
        "p=$(g rev-parse --show-prefix 2>/dev/null); rc=$?\n{}echo $rc\n{}printf '%s\\n' \"$p\"\nexit 0\n",
        sec("RC"),
        sec("PREFIX")
    );
    let Out::Ok(text) = sh(app, &r, &body).await? else {
        return Ok(json!({"root": null}));
    };
    let s = sections(&text);
    if section(&s, "RC").trim() != "0" {
        return Ok(json!({"root": null}));
    }
    let up = section(&s, "PREFIX")
        .trim()
        .split('/')
        .filter(|x| !x.is_empty())
        .count();
    // La racine du dépôt au-dessus de la racine déclarée n'est pas à nous.
    let Some(keep) = r.segs.len().checked_sub(up) else {
        return Ok(json!({"root": null}));
    };
    Ok(json!({"root": r.shown(&r.segs[..keep])}))
}

/// `GET /api/git/status?path=`
pub(super) async fn status(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(status_inner(&app, uri.query()).await)
}

async fn status_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let Some(r) = repo(app, path_param(&p)?).await? else {
        return Ok(Value::Null);
    };
    let body = format!(
        "out=$(g status --porcelain=v2 --branch 2>/dev/null); rc=$?\n{}echo $rc\n{}printf '%s\\n' \"$out\"\n\
if [ $rc -eq 0 ]; then\n{}{DEFAULT_NAME}{}g diff --numstat HEAD 2>/dev/null\nfi\nexit 0\n",
        sec("RC"),
        sec("STATUS"),
        sec("DEFAULT"),
        sec("NUMSTAT"),
    );
    let Out::Ok(text) = sh(app, &r, &body).await? else {
        return Ok(Value::Null);
    };
    let s = sections(&text);
    if section(&s, "RC").trim() != "0" {
        return Ok(Value::Null);
    }
    let parsed = parse_status(section(&s, "STATUS"));
    let counts = parse_numstat(section(&s, "NUMSTAT"));
    let default = section(&s, "DEFAULT").trim();
    let count = |f: fn(&Entry) -> bool| parsed.entries.iter().filter(|e| f(e)).count();
    let files: Vec<Value> = parsed
        .entries
        .iter()
        .take(FILES_MAX)
        .map(|e| {
            json!({
                "path": e.path,
                "staged": e.staged(),
                "unstaged": e.unstaged(),
                "untracked": e.untracked(),
                "conflicted": e.conflicted(),
            })
        })
        .collect();
    Ok(json!({
        "branch": parsed.branch,
        "defaultBranch": if default.is_empty() { Value::Null } else { json!(default) },
        "detached": parsed.detached,
        "ahead": parsed.ahead,
        "behind": parsed.behind,
        "staged": count(Entry::staged),
        "unstaged": count(Entry::unstaged),
        "untracked": count(Entry::untracked),
        "conflicted": count(Entry::conflicted),
        "changed": parsed.entries.len(),
        "added": counts.values().map(|c| c.0).sum::<i64>(),
        "removed": counts.values().map(|c| c.1).sum::<i64>(),
        "files": files,
    }))
}

struct Row {
    path: String,
    added: i64,
    removed: i64,
    status: String,
    staged: bool,
}

/// Les lignes de fichiers non suivis sans compte : leur nombre de lignes, lu par `git diff
/// --no-index` (un seul appel pour tous).
async fn fill_untracked(app: &AppState, repo: &Repo, rows: &mut [Row]) -> Result<(), RestError> {
    let todo: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.status == "?" && r.added == 0 && r.removed == 0)
        .map(|(i, _)| i)
        .take(UNTRACKED_COUNT_MAX)
        .collect();
    if todo.is_empty() {
        return Ok(());
    }
    let mut body = String::new();
    for (k, &i) in todo.iter().enumerate() {
        body.push_str(&sec(&format!("U{k}")));
        body.push_str(&format!(
            "g diff --no-index --numstat -- /dev/null {} 2>/dev/null\n",
            quote(&rows[i].path)
        ));
    }
    body.push_str("exit 0\n");
    let Out::Ok(text) = sh(app, repo, &body).await? else {
        return Ok(());
    };
    let s = sections(&text);
    for (k, &i) in todo.iter().enumerate() {
        let first = section(&s, &format!("U{k}"))
            .lines()
            .next()
            .and_then(|l| l.split('\t').next())
            .unwrap_or("");
        rows[i].added = first.parse().unwrap_or(0);
    }
    Ok(())
}

fn review_json(mut rows: Vec<Row>, base: Option<&str>) -> Value {
    rows.sort_by(|a, b| a.path.cmp(&b.path));
    let files: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "path": r.path,
                "added": r.added,
                "removed": r.removed,
                "status": r.status,
                "staged": r.staged,
            })
        })
        .collect();
    json!({"files": files, "base": base})
}

fn numstat_rows(counts: &HashMap<String, (i64, i64)>) -> Vec<Row> {
    counts
        .iter()
        .map(|(path, (a, r))| Row {
            path: path.clone(),
            added: *a,
            removed: *r,
            status: "M".into(),
            staged: false,
        })
        .collect()
}

/// `GET /api/git/review/list?path=&scope=uncommitted|branch|lastTurn[&base=]`
pub(super) async fn review_list(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(review_list_inner(&app, uri.query()).await)
}

async fn review_list_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let empty = json!({"files": [], "base": null});
    let Some(r) = repo(app, path_param(&p)?).await? else {
        return Ok(empty);
    };
    let scope = p.get("scope").unwrap_or("uncommitted");
    let base_arg = p.get("base").filter(|b| !b.is_empty());
    if let Some(b) = base_arg {
        if !valid_ref(b) {
            return Err(detail(StatusCode::BAD_REQUEST, "Invalid base"));
        }
    }
    match scope {
        "branch" => {
            let body = format!(
                "{BRANCH_BASE}{}echo \"$base\"\nif [ -n \"$base\" ]; then\n{}g diff --numstat \"$base...HEAD\" 2>/dev/null\nfi\nexit 0\n",
                sec("BASE"),
                sec("NUMSTAT"),
            );
            let Out::Ok(text) = sh(app, &r, &body).await? else {
                return Ok(empty);
            };
            let s = sections(&text);
            let base = section(&s, "BASE").trim().to_owned();
            if base.is_empty() {
                return Ok(empty);
            }
            let mut rows = numstat_rows(&parse_numstat(section(&s, "NUMSTAT")));
            fill_untracked(app, &r, &mut rows).await?;
            Ok(review_json(rows, Some(&base)))
        }
        "lastTurn" => {
            let Some(base) = base_arg else {
                return Ok(empty);
            };
            let body = format!(
                "{}g diff --numstat {} 2>/dev/null\n{}g status --porcelain=v2 2>/dev/null\nexit 0\n",
                sec("NUMSTAT"),
                quote(base),
                sec("STATUS"),
            );
            let Out::Ok(text) = sh(app, &r, &body).await? else {
                return Ok(empty);
            };
            let s = sections(&text);
            let counts = parse_numstat(section(&s, "NUMSTAT"));
            let mut rows = numstat_rows(&counts);
            for e in parse_status(section(&s, "STATUS")).entries {
                if e.untracked() && !counts.contains_key(&e.path) {
                    rows.push(Row {
                        path: e.path,
                        added: 0,
                        removed: 0,
                        status: "?".into(),
                        staged: false,
                    });
                }
            }
            fill_untracked(app, &r, &mut rows).await?;
            Ok(review_json(rows, Some(base)))
        }
        _ => {
            let body = format!(
                "out=$(g status --porcelain=v2 2>/dev/null); rc=$?\n{}echo $rc\n{}printf '%s\\n' \"$out\"\n{}g diff --cached --numstat 2>/dev/null\n{}g diff --numstat 2>/dev/null\nexit 0\n",
                sec("RC"),
                sec("STATUS"),
                sec("STAGED"),
                sec("UNSTAGED"),
            );
            let Out::Ok(text) = sh(app, &r, &body).await? else {
                return Ok(empty);
            };
            let s = sections(&text);
            if section(&s, "RC").trim() != "0" {
                return Ok(empty);
            }
            let staged = parse_numstat(section(&s, "STAGED"));
            let unstaged = parse_numstat(section(&s, "UNSTAGED"));
            let mut rows: Vec<Row> = parse_status(section(&s, "STATUS"))
                .entries
                .iter()
                .map(|e| {
                    let (sa, sr) = staged.get(&e.path).copied().unwrap_or((0, 0));
                    let (ua, ur) = unstaged.get(&e.path).copied().unwrap_or((0, 0));
                    Row {
                        path: e.path.clone(),
                        added: sa + ua,
                        removed: sr + ur,
                        status: e.letter(),
                        staged: e.staged(),
                    }
                })
                .collect();
            fill_untracked(app, &r, &mut rows).await?;
            Ok(review_json(rows, None))
        }
    }
}

const DIFF_FLAGS: &str = "--no-ext-diff --no-textconv --no-renames";

/// Le diff d'un fichier non suivi, comme un fichier entièrement ajouté.
fn all_add(plain: &str) -> String {
    format!(
        "if [ -f {f} ]; then g diff --no-index --no-ext-diff --no-textconv -- /dev/null {f} 2>/dev/null; fi\n",
        f = quote(plain)
    )
}

/// `GET /api/git/review/diff?path=&file=[&scope=][&base=][&staged=]`
pub(super) async fn review_diff(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(review_diff_inner(&app, uri.query()).await)
}

async fn review_diff_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let (spec, plain) = pathspec(
        p.get("file")
            .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "file is required"))?,
    )?;
    let Some(r) = repo(app, path_param(&p)?).await? else {
        return Ok(json!({"diff": ""}));
    };
    let spec = quote(&spec);
    let base_arg = p.get("base").filter(|b| !b.is_empty());
    if let Some(b) = base_arg {
        if !valid_ref(b) {
            return Err(detail(StatusCode::BAD_REQUEST, "Invalid base"));
        }
    }
    let body = match p.get("scope").unwrap_or("uncommitted") {
        "branch" => format!(
            "{BRANCH_BASE}if [ -n \"$base\" ]; then g diff {DIFF_FLAGS} \"$base...HEAD\" -- {spec} 2>/dev/null; fi\nexit 0\n"
        ),
        "lastTurn" => match base_arg {
            Some(b) => format!(
                "g diff {DIFF_FLAGS} {} -- {spec} 2>/dev/null\nexit 0\n",
                quote(b)
            ),
            None => return Ok(json!({"diff": ""})),
        },
        _ if truthy(p.get("staged")) => {
            format!("g diff --cached {DIFF_FLAGS} -- {spec} 2>/dev/null\nexit 0\n")
        }
        _ => format!(
            "d=$(g diff {DIFF_FLAGS} -- {spec} 2>/dev/null)\n\
if [ -n \"$(printf %s \"$d\" | tr -d ' \\t\\r\\n')\" ]; then printf '%s\\n' \"$d\"; else\n{}fi\nexit 0\n",
            all_add(&plain)
        ),
    };
    let text = match sh(app, &r, &body).await? {
        Out::Ok(t) => t,
        Out::Failed(_) => String::new(),
    };
    Ok(json!({"diff": text}))
}

/// `GET /api/git/file-diff?path=&file=` : l'arbre de travail contre HEAD.
pub(super) async fn file_diff(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(file_diff_inner(&app, uri.query()).await)
}

async fn file_diff_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let (spec, plain) = pathspec(
        p.get("file")
            .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "file is required"))?,
    )?;
    let Some(r) = repo(app, path_param(&p)?).await? else {
        return Ok(json!({"diff": ""}));
    };
    let spec = quote(&spec);
    let body = format!(
        "d=$(g diff HEAD {DIFF_FLAGS} -- {spec} 2>/dev/null)\n\
if [ -n \"$(printf %s \"$d\" | tr -d ' \\t\\r\\n')\" ]; then printf '%s\\n' \"$d\"; else\n\
case \"$(g status --porcelain -- {spec} 2>/dev/null)\" in '??'*)\n{}esac\nfi\nexit 0\n",
        all_add(&plain)
    );
    let text = match sh(app, &r, &body).await? {
        Out::Ok(t) => t,
        Out::Failed(_) => String::new(),
    };
    Ok(json!({"diff": text}))
}

/// `GET /api/git/review/commit-context?path=` : le diff de ce qui sera commité et les sujets
/// récents, pour rédiger un message.
pub(super) async fn commit_context(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(commit_context_inner(&app, uri.query()).await)
}

async fn commit_context_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let empty = json!({"diff": "", "recent": ""});
    let Some(r) = repo(app, path_param(&p)?).await? else {
        return Ok(empty);
    };
    let body = format!(
        "st=$(g status --porcelain=v2 2>/dev/null); rc=$?\n{}echo $rc\n{}printf '%s\\n' \"$st\"\n\
if [ $rc -eq 0 ]; then\n{}\
if printf '%s\\n' \"$st\" | grep -q '^[12] [^.]'; then g diff --cached --no-ext-diff --no-textconv 2>/dev/null; \
else g diff HEAD --no-ext-diff --no-textconv 2>/dev/null; fi\n\
{}g log -n 10 --pretty=format:%s 2>/dev/null\nfi\nexit 0\n",
        sec("RC"),
        sec("STATUS"),
        sec("DIFF"),
        sec("RECENT"),
    );
    let Out::Ok(text) = sh(app, &r, &body).await? else {
        return Ok(empty);
    };
    let s = sections(&text);
    if section(&s, "RC").trim() != "0" {
        return Ok(empty);
    }
    let mut diff = section(&s, "DIFF").to_owned();
    let total = diff.chars().count();
    if total > COMMIT_CONTEXT_MAX_CHARS {
        diff = diff.chars().take(COMMIT_CONTEXT_MAX_CHARS).collect();
        diff.push_str(&format!(
            "\n# diff truncated: {} chars omitted\n",
            total - COMMIT_CONTEXT_MAX_CHARS
        ));
    }
    let untracked: Vec<String> = parse_status(section(&s, "STATUS"))
        .entries
        .into_iter()
        .filter(Entry::untracked)
        .map(|e| e.path)
        .collect();
    if !untracked.is_empty() {
        diff.push_str("\n# New (untracked) files:\n");
        for p in untracked.iter().take(COMMIT_CONTEXT_UNTRACKED_MAX) {
            diff.push_str(&format!("#   {p}\n"));
        }
        if untracked.len() > COMMIT_CONTEXT_UNTRACKED_MAX {
            diff.push_str(&format!(
                "#   ... {} more omitted\n",
                untracked.len() - COMMIT_CONTEXT_UNTRACKED_MAX
            ));
        }
    }
    Ok(json!({"diff": diff, "recent": section(&s, "RECENT").trim_end()}))
}

/// `GET /api/git/review/rev-parse?path=[&ref=]`
pub(super) async fn rev_parse(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(rev_parse_inner(&app, uri.query()).await)
}

async fn rev_parse_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let reference = p.get("ref").filter(|x| !x.is_empty()).unwrap_or("HEAD");
    if !valid_ref(reference) {
        return Err(detail(StatusCode::BAD_REQUEST, "Invalid ref"));
    }
    let Some(r) = repo(app, path_param(&p)?).await? else {
        return Ok(json!({"sha": null}));
    };
    let body = format!(
        "g rev-parse --verify --quiet {} 2>/dev/null\nexit 0\n",
        quote(reference)
    );
    let sha = match sh(app, &r, &body).await? {
        Out::Ok(t) => t.trim().to_owned(),
        Out::Failed(_) => String::new(),
    };
    Ok(json!({"sha": if sha.is_empty() { Value::Null } else { json!(sha) }}))
}

/// Un chemin réel d'un arbre de travail, rendu sous la racine déclarée (jamais en clair).
fn shown_real(app: &AppState, repo: &Repo, real: &str) -> Option<String> {
    let virt = app.sessions.roots.designate(real)?;
    match neo_core::roots::split_virtual(&virt) {
        neo_core::roots::Virtual::Root { name, rel } if name == repo.name => {
            let segs: Vec<String> = rel
                .split('/')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            Some(repo.shown(&segs))
        }
        _ => None,
    }
}

struct Tree {
    path: String,
    branch: Option<String>,
    detached: bool,
    locked: bool,
}

fn parse_worktrees(text: &str) -> Vec<Tree> {
    let mut trees: Vec<Tree> = Vec::new();
    for line in text.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            trees.push(Tree {
                path: p.trim().to_owned(),
                branch: None,
                detached: false,
                locked: false,
            });
        } else if let Some(t) = trees.last_mut() {
            if let Some(b) = line.strip_prefix("branch ") {
                t.branch = Some(b.trim().replacen("refs/heads/", "", 1));
            } else if line == "detached" {
                t.detached = true;
            } else if line.starts_with("locked") {
                t.locked = true;
            }
        }
    }
    trees
}

/// `GET /api/git/worktrees?path=`
pub(super) async fn worktrees(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(worktrees_inner(&app, uri.query()).await)
}

async fn worktrees_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let Some(r) = repo(app, path_param(&p)?).await? else {
        return Ok(json!({"worktrees": []}));
    };
    let text = match sh(app, &r, "g worktree list --porcelain 2>/dev/null\nexit 0\n").await? {
        Out::Ok(t) => t,
        Out::Failed(_) => String::new(),
    };
    let list: Vec<Value> = parse_worktrees(&text)
        .into_iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let path = shown_real(app, &r, &t.path)?;
            Some(json!({
                "path": path, "branch": t.branch, "isMain": i == 0,
                "detached": t.detached, "locked": t.locked,
            }))
        })
        .collect();
    Ok(json!({"worktrees": list}))
}

fn ref_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `GET /api/git/branches?path=` : les branches locales, puis les distantes sans branche locale.
pub(super) async fn branches(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(branches_inner(&app, uri.query()).await)
}

async fn branches_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let Some(r) = repo(app, path_param(&p)?).await? else {
        return Ok(json!({"branches": []}));
    };
    let fmt = "--format='%(refname:short)' --sort=-committerdate";
    let body = format!(
        "{}g for-each-ref {fmt} refs/heads 2>/dev/null\n{}g for-each-ref {fmt} refs/remotes 2>/dev/null\n\
{}{DEFAULT_BRANCH}{}g worktree list --porcelain 2>/dev/null\nexit 0\n",
        sec("LOCAL"),
        sec("REMOTE"),
        sec("DEFAULT"),
        sec("TREES"),
    );
    let Out::Ok(text) = sh(app, &r, &body).await? else {
        return Ok(json!({"branches": []}));
    };
    let s = sections(&text);
    let locals = ref_lines(section(&s, "LOCAL"));
    if locals.is_empty() {
        return Ok(json!({"branches": []}));
    }
    let trunk = section(&s, "DEFAULT").trim().to_owned();
    let by_branch: HashMap<String, String> = parse_worktrees(section(&s, "TREES"))
        .into_iter()
        .filter_map(|t| Some((t.branch?, shown_real(app, &r, &t.path)?)))
        .collect();
    let checked_out: std::collections::HashSet<String> = parse_worktrees(section(&s, "TREES"))
        .into_iter()
        .filter_map(|t| t.branch)
        .collect();
    let remotes: Vec<String> = ref_lines(section(&s, "REMOTE"))
        .into_iter()
        .filter(|n| {
            !n.ends_with("/HEAD")
                && !locals
                    .iter()
                    .any(|l| l == n.split_once('/').map_or(n.as_str(), |x| x.1))
        })
        .collect();
    let mut rows: Vec<Value> = locals
        .iter()
        .map(|n| {
            json!({
                "name": n,
                "checkedOut": checked_out.contains(n),
                "isDefault": !trunk.is_empty() && *n == trunk,
                "isRemote": false,
                "worktreePath": by_branch.get(n),
            })
        })
        .collect();
    rows.extend(remotes.iter().map(|n| {
        json!({"name": n, "checkedOut": false, "isDefault": false, "isRemote": true, "worktreePath": null})
    }));
    Ok(json!({"branches": rows}))
}

/// `GET /api/git/base-branches?path=`
pub(super) async fn base_branches(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(base_branches_inner(&app, uri.query()).await)
}

async fn base_branches_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let Some(r) = repo(app, path_param(&p)?).await? else {
        return Ok(json!({"branches": []}));
    };
    let body = format!(
        "{}g for-each-ref --format='%(refname:short)' --sort=-committerdate refs/heads refs/remotes 2>/dev/null\n{}\
g symbolic-ref --quiet --short refs/remotes/origin/HEAD 2>/dev/null\n{}{DEFAULT_BRANCH}exit 0\n",
        sec("NAMES"),
        sec("ORIGIN"),
        sec("DEFAULT"),
    );
    let Out::Ok(text) = sh(app, &r, &body).await? else {
        return Ok(json!({"branches": []}));
    };
    let s = sections(&text);
    let names = section(&s, "NAMES");
    let default = {
        let o = section(&s, "ORIGIN").trim();
        if o.is_empty() {
            section(&s, "DEFAULT").trim()
        } else {
            o
        }
    };
    let rows: Vec<Value> = ref_lines(names)
        .into_iter()
        .map(|n| {
            json!({
                "name": n,
                "isRemote": n.starts_with("origin/"),
                "isDefault": !default.is_empty() && n == default,
            })
        })
        .collect();
    Ok(json!({"branches": rows}))
}

/// `GET /api/git/gh-auth` : pas de `gh` pour le démon.
pub(super) async fn gh_auth(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    Json(json!({"available": false, "authenticated": false})).into_response()
}

/// `GET /api/git/review/ship-info?path=` : sans `gh`, pas de demande de fusion.
pub(super) async fn ship_info(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    Json(json!({"ghReady": false, "pr": null})).into_response()
}

/// `POST /api/git/review/pr-list`
pub(super) async fn pr_list(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    Json(json!({"ghReady": false, "prs": []})).into_response()
}

// ------------------------------------------------------------------ écritures

const NO_PUSH: &str =
    "Push is not available on this server: the tool daemon holds no git credentials";

/// `POST /api/git/review/push` et `create-pr` : refusés, avec un texte fixe.
pub(super) async fn push(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    detail(StatusCode::BAD_REQUEST, NO_PUSH).into_response()
}

enum Op {
    Stage,
    Unstage,
    Revert,
}

/// `POST /api/git/review/stage` `{path, file?}`
pub(super) async fn stage(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    mutate(app, headers, body, Op::Stage).await
}

/// `POST /api/git/review/unstage` `{path, file?}`
pub(super) async fn unstage(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    mutate(app, headers, body, Op::Unstage).await
}

/// `POST /api/git/review/revert` `{path, file}` : l'arbre entier n'est jamais remis à HEAD.
pub(super) async fn revert(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    mutate(app, headers, body, Op::Revert).await
}

async fn mutate(app: AppState, headers: HeaderMap, body: Bytes, op: Op) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(mutate_inner(&app, &body, op).await)
}

async fn mutate_inner(app: &AppState, body: &Bytes, op: Op) -> Result<Value, RestError> {
    let v = json_body(body)?;
    let path = field(&v, "path")
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "path is required"))?;
    let file = field(&v, "file").filter(|s| !s.is_empty());
    let spec = file.map(pathspec).transpose()?.map(|(s, _)| quote(&s));
    let command = match (&op, &spec) {
        (Op::Stage, Some(s)) => format!("g add -- {s} 2>&1\n"),
        (Op::Stage, None) => "g add -A 2>&1\n".to_owned(),
        (Op::Unstage, Some(s)) => format!("g reset -q HEAD -- {s} 2>&1\n"),
        (Op::Unstage, None) => "g reset -q HEAD 2>&1\n".to_owned(),
        (Op::Revert, Some(s)) => {
            format!("g checkout HEAD -- {s} >/dev/null 2>&1\ng clean -fd -- {s} >/dev/null 2>&1\nexit 0\n")
        }
        (Op::Revert, None) => {
            return Err(detail(
                StatusCode::BAD_REQUEST,
                "file is required: the whole tree is never reverted",
            ))
        }
    };
    let r = repo_or_404(app, path).await?;
    write(app, &r, &command).await?;
    Ok(json!({"ok": true}))
}

/// `POST /api/git/review/commit` `{path, message, push?}` : commit ce qui est en index (tout, si
/// rien n'y est). Le push est refusé AVANT de commiter.
pub(super) async fn commit(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(commit_inner(&app, &body).await)
}

async fn commit_inner(app: &AppState, body: &Bytes) -> Result<Value, RestError> {
    let v = json_body(body)?;
    let path = field(&v, "path")
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "path is required"))?;
    let message = field(&v, "message").unwrap_or("");
    if message.trim().is_empty() || message.len() > MESSAGE_MAX || message.contains('\0') {
        return Err(detail(StatusCode::BAD_REQUEST, "Invalid commit message"));
    }
    if v.get("push").and_then(Value::as_bool) == Some(true) {
        return Err(detail(StatusCode::BAD_REQUEST, NO_PUSH));
    }
    let r = repo_or_404(app, path).await?;
    // Sans identité connue du démon : celle de Neo (une identité du dépôt prévaut).
    let command = format!(
        "if g var GIT_AUTHOR_IDENT >/dev/null 2>&1 && g var GIT_COMMITTER_IDENT >/dev/null 2>&1; then \
set --; else set -- -c user.name=Neo -c user.email=neo@localhost; fi\n\
n=$(g status --porcelain=v2 2>/dev/null | grep -c '^[12] [^.]')\n\
if [ \"$n\" -eq 0 ]; then g add -A 2>&1 || exit $?; fi\n\
g \"$@\" commit -m {} 2>&1\n",
        quote(message)
    );
    write(app, &r, &command).await?;
    Ok(json!({"ok": true}))
}

/// `POST /api/git/branch/switch` `{path, branch}`
pub(super) async fn switch_branch(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(switch_inner(&app, &body).await)
}

async fn switch_inner(app: &AppState, body: &Bytes) -> Result<Value, RestError> {
    let v = json_body(body)?;
    let path = field(&v, "path")
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "path is required"))?;
    let target = sanitize_branch(field(&v, "branch").unwrap_or(""));
    if target.is_empty() {
        return Err(detail(StatusCode::BAD_REQUEST, "Branch name is required."));
    }
    let r = repo_or_404(app, path).await?;
    write(app, &r, &format!("g switch {} 2>&1\n", quote(&target))).await?;
    Ok(json!({"branch": target}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_survives_a_single_quote_and_shell_characters() {
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's $(x)"), "'it'\\''s $(x)'");
    }

    #[test]
    fn the_footer_of_the_daemon_is_split_off() {
        assert_eq!(split_footer("a\nb\n[exit code 0]"), ("a\nb\n", Some(0)));
        assert_eq!(split_footer("boom\n[exit code 128]"), ("boom\n", Some(128)));
        assert_eq!(split_footer("no footer"), ("no footer", None));
        // Not at the start of a line: part of the output.
        assert_eq!(split_footer("x [exit code 1]"), ("x [exit code 1]", None));
    }

    #[test]
    fn git_quoted_paths_are_decoded() {
        assert_eq!(unquote("plain"), "plain");
        assert_eq!(unquote("\"a\\tb\""), "a\tb");
        assert_eq!(unquote("\"say \\\"hi\\\"\""), "say \"hi\"");
        assert_eq!(unquote("\"caf\\303\\251\""), "café");
        assert_eq!(unquote("\"back\\\\slash\""), "back\\slash");
    }

    #[test]
    fn renames_resolve_to_the_new_path() {
        assert_eq!(resolve_rename("a.txt"), "a.txt");
        assert_eq!(resolve_rename("old.txt => new.txt"), "new.txt");
        assert_eq!(resolve_rename("src/{old => new}/f.rs"), "src/new/f.rs");
        assert_eq!(resolve_rename("{ => sub}/f.rs"), "sub/f.rs");
    }

    #[test]
    fn porcelain_v2_is_parsed_with_branch_counts_renames_and_odd_paths() {
        let text = "# branch.oid abc\n# branch.head main\n# branch.upstream origin/main\n# branch.ab +2 -1\n\
1 .M N... 100644 100644 100644 aaa bbb src/lib.rs\n\
1 A. N... 000000 100644 100644 000 ccc new.txt\n\
2 R. N... 100644 100644 100644 aaa bbb R100 moved.txt\told.txt\n\
u UU N... 100644 100644 100644 100644 a b c conflict.txt\n\
? untracked.txt\n\
? \"with\\ttab.txt\"\n";
        let p = parse_status(text);
        assert_eq!(p.branch.as_deref(), Some("main"));
        assert!(!p.detached);
        assert_eq!((p.ahead, p.behind), (2, 1));
        let paths: Vec<&str> = p.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "src/lib.rs",
                "new.txt",
                "moved.txt",
                "conflict.txt",
                "untracked.txt",
                "with\ttab.txt"
            ]
        );
        let e = &p.entries;
        assert!(!e[0].staged() && e[0].unstaged() && e[0].letter() == "M");
        assert!(e[1].staged() && !e[1].unstaged() && e[1].letter() == "A");
        assert!(e[2].staged() && e[2].letter() == "R");
        assert!(e[3].conflicted() && e[3].letter() == "U");
        assert!(e[4].untracked() && e[4].unstaged() && e[4].letter() == "?");
    }

    #[test]
    fn a_detached_head_has_no_branch() {
        let p = parse_status("# branch.head (detached)\n");
        assert!(p.detached && p.branch.is_none());
    }

    #[test]
    fn numstat_counts_binaries_as_zero_and_resolves_renames() {
        let m = parse_numstat("3\t1\tsrc/a.rs\n-\t-\timg.png\n2\t0\tdir/{x => y}/f\n");
        assert_eq!(m["src/a.rs"], (3, 1));
        assert_eq!(m["img.png"], (0, 0));
        assert_eq!(m["dir/y/f"], (2, 0));
    }

    #[test]
    fn branch_names_are_rewritten_like_the_upstream() {
        assert_eq!(sanitize_branch("feature/new thing"), "feature/new-thing");
        assert_eq!(sanitize_branch("  --x..y// "), "x.y");
        assert_eq!(sanitize_branch("a;b$(c)"), "abc");
        assert_eq!(sanitize_branch("-rf"), "rf");
        assert_eq!(sanitize_branch(""), "");
    }

    #[test]
    fn refs_and_pathspecs_refuse_what_could_be_an_option_or_escape() {
        assert!(valid_ref("HEAD") && valid_ref("origin/main") && valid_ref("abc123^"));
        assert!(
            !valid_ref("--output=x") && !valid_ref("a b") && !valid_ref("a;b") && !valid_ref("")
        );
        assert_eq!(
            pathspec(":(literal)a/b.txt").ok().unwrap(),
            (":(literal)a/b.txt".into(), "a/b.txt".into())
        );
        assert_eq!(pathspec("a b.txt").ok().unwrap().1, "a b.txt");
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../b",
            ":(top)x",
            ":!x",
            "a\0b",
        ] {
            assert!(pathspec(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn sections_are_split_on_their_marker_lines_and_diff_hunks_are_not_markers() {
        let text = format!("{SEC} A\none\n@@ -1 +1 @@\n{SEC} B\ntwo\n");
        let s = sections(&text);
        assert_eq!(section(&s, "A"), "one\n@@ -1 +1 @@\n");
        assert_eq!(section(&s, "B"), "two\n");
        assert_eq!(section(&s, "C"), "");
    }

    #[test]
    fn worktrees_are_listed_main_first() {
        let t = parse_worktrees(
            "worktree /r\nHEAD aaa\nbranch refs/heads/main\n\nworktree /r/.w/x\nHEAD bbb\ndetached\nlocked\n",
        );
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].branch.as_deref(), Some("main"));
        assert!(t[1].detached && t[1].locked && t[1].branch.is_none());
    }
}
