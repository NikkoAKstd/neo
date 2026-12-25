//! Complétion du composeur de hermex : `complete.path` (chemins de l'espace de travail de la
//! session) et `complete.slash` (commandes de skills). Formes de `methods_complete.py` et de
//! `command_discovery.py` de hermes-agent : `{items: [{text, display, meta}]}` ; aucune n'a été
//! essayée avec l'app réelle.
//!
//! Écarts assumés :
//! - Le serveur ne voit pas les dossiers de l'hôte : `complete.path` ne complète que l'espace de
//!   travail d'UNE session (`session_id` requis), par les outils du démon (`list_dir`). Sans
//!   session (choix d'un dossier, `complete.path {word, cwd}`), la réponse est vide.
//! - Un mot `@fichier` (au moins 2 caractères, sans `/`) cherche le nom dans l'arborescence jusqu'à
//!   [`FUZZY_DEPTH`] niveaux (le démon borne la liste) ; les dossiers cachés et `node_modules`,
//!   `target`, `__pycache__` en sont exclus.
//! - Les mentions de profils (`@profil`), de plugins et les directives (`@diff`, `@url:`…) ne sont
//!   pas proposées.
//! - `complete.slash` complète le NOM d'une commande de skill ; il n'y a pas de commande native
//!   à arguments, donc l'étape « argument » (`/personality `) répond une liste vide.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use neo_protocol::RpcError;
use neo_store::profile::DEFAULT_PROFILE;
use neo_store::SessionId;
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::{handler, opt_string, params_object, SessionLayer};
use crate::rest::fs::parse_list;
use crate::ws::Ctx;

/// Propositions renvoyées au plus.
const MAX_ITEMS: usize = 30;
/// Niveaux explorés par la recherche d'un nom.
const FUZZY_DEPTH: u64 = 4;
/// Longueur minimale d'un nom cherché dans toute l'arborescence.
const MIN_FUZZY: usize = 2;
const CALL_TIMEOUT_S: u64 = 20;
const LIST_OUTPUT: usize = 1024 * 1024;
/// Dossiers qu'une recherche de nom n'explore pas.
const SKIPPED_DIRS: [&str; 3] = ["node_modules", "target", "__pycache__"];

/// Enregistre les méthodes de ce module.
pub(super) fn register(d: &mut crate::ws::Dispatcher, layer: &Arc<SessionLayer>) {
    d.register("complete.path", handler(layer, path));
    d.register("complete.slash", handler(layer, slash));
}

fn item(text: String, display: String, meta: &str) -> Value {
    json!({"text": text, "display": display, "meta": meta})
}

fn nothing() -> Value {
    json!({ "items": [] })
}

/// Une entrée de l'espace de travail : chemin relatif (sans `/` final) et genre.
struct Entry {
    path: String,
    dir: bool,
}

impl Entry {
    fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// `list_dir` du démon sur `dir` (relatif à l'espace de travail), `depth` niveaux. `None` : le
/// démon est absent, a refusé ou n'a pas répondu.
async fn list(layer: &SessionLayer, session: &str, dir: &str, depth: u64) -> Option<Vec<Entry>> {
    static N: AtomicU64 = AtomicU64::new(0);
    let client = layer.tools.clone()?;
    let (tx, _rx) = mpsc::channel(1);
    let out = client
        .exec(
            session,
            &format!("complete-{:x}", N.fetch_add(1, Ordering::Relaxed)),
            "list_dir",
            json!({"path": dir, "depth": depth}),
            Limits {
                timeout_s: CALL_TIMEOUT_S,
                max_output: LIST_OUTPUT,
            },
            tx,
        )
        .await
        .ok()?;
    Some(
        parse_list(&out.content)
            .into_iter()
            .map(|(path, dir)| Entry { path, dir })
            .collect(),
    )
}

/// Un dossier ou un fichier caché, ou un dossier qu'une recherche de nom n'explore pas.
fn skipped(path: &str) -> bool {
    path.split('/')
        .any(|s| s.starts_with('.') || SKIPPED_DIRS.contains(&s))
}

/// Rang d'une entrée pour la recherche d'un nom : le nom commence par la requête, puis le contient.
fn rank(e: &Entry, query: &str) -> Option<(u8, usize)> {
    let name = e.name().to_lowercase();
    if name.starts_with(query) {
        Some((0, e.path.len()))
    } else if name.contains(query) {
        Some((1, e.path.len()))
    } else {
        None
    }
}

/// Le mot sans son `@` et son genre : `(contexte « @ », genre demandé, reste)`.
fn parse_word(word: &str) -> (bool, &'static str, &str) {
    let Some(query) = word.strip_prefix('@') else {
        return (false, "", word);
    };
    match query {
        "file" => (true, "file", ""),
        "folder" => (true, "folder", ""),
        _ => match query.split_once(':') {
            Some(("file", rest)) => (true, "file", rest),
            Some(("folder", rest)) => (true, "folder", rest),
            _ => (true, "", query),
        },
    }
}

/// Texte proposé : `@file:chemin`, `@folder:chemin/` dans un mot `@…`, le chemin seul sinon.
fn proposal(context: bool, e: &Entry) -> String {
    match (context, e.dir) {
        (true, true) => format!("@folder:{}/", e.path),
        (true, false) => format!("@file:{}", e.path),
        (false, true) => format!("{}/", e.path),
        (false, false) => e.path.clone(),
    }
}

fn to_item(context: bool, e: &Entry) -> Value {
    let name = e.name();
    item(
        proposal(context, e),
        if e.dir {
            format!("{name}/")
        } else {
            name.to_owned()
        },
        if e.dir { "dir" } else { "file" },
    )
}

/// `complete.path {word, session_id}` → `{items}`.
async fn path(layer: Arc<SessionLayer>, _ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let word = opt_string(&p, "word")?.unwrap_or_default();
    // Sans session il n'y a pas d'espace de travail à lister (voir l'en-tête).
    if word.is_empty() || p.get("session_id").is_none_or(Value::is_null) {
        return Ok(nothing());
    }
    let s = layer.resolve(&p).await?;
    let (context, kind, query) = parse_word(&word);
    // `@/chemin` : « depuis ici » ; un chemin absolu ou qui remonte n'est jamais proposé.
    let query = if context {
        query.trim_start_matches('/')
    } else {
        query
    };
    if query.starts_with('/') || query.split('/').any(|s| s == "..") || query.contains('\0') {
        return Ok(nothing());
    }

    let fuzzy = context
        && !query.contains('/')
        && query.trim().chars().count() >= MIN_FUZZY
        && kind != "folder";
    let mut entries: Vec<Entry> = if fuzzy {
        let q = query.trim().to_lowercase();
        let Some(all) = list(&layer, &s.stored_id, ".", FUZZY_DEPTH).await else {
            return Ok(nothing());
        };
        let mut hits: Vec<_> = all
            .into_iter()
            .filter(|e| !skipped(&e.path))
            .filter(|e| kind != "file" || !e.dir)
            .filter_map(|e| rank(&e, &q).map(|r| (r, e)))
            .collect();
        hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.path.cmp(&b.1.path)));
        hits.into_iter().map(|(_, e)| e).collect()
    } else {
        // Listing : le dossier saisi (`src/` ou `.`), filtré par le début du nom qui suit.
        let (dir, prefix) = match query.rfind('/') {
            Some(i) => (&query[..i], &query[i + 1..]),
            None if query == "." || query.is_empty() => (".", ""),
            None => (".", query),
        };
        let dir = if dir.is_empty() { "." } else { dir };
        let prefix = prefix.to_lowercase();
        let Some(all) = list(&layer, &s.stored_id, dir, 1).await else {
            return Ok(nothing());
        };
        let mut hits: Vec<Entry> = all
            .into_iter()
            .filter(|e| prefix.starts_with('.') || !e.name().starts_with('.'))
            .filter(|e| e.name().to_lowercase().starts_with(&prefix))
            .filter(|e| match kind {
                "file" => !e.dir,
                "folder" => e.dir,
                _ => true,
            })
            .collect();
        // Les dossiers d'abord, puis par nom.
        hits.sort_by(|a, b| {
            b.dir
                .cmp(&a.dir)
                .then_with(|| a.name().to_lowercase().cmp(&b.name().to_lowercase()))
        });
        hits
    };
    entries.truncate(MAX_ITEMS);
    let items: Vec<Value> = entries.iter().map(|e| to_item(context, e)).collect();
    Ok(json!({ "items": items }))
}

/// `complete.slash {text, session_id?}` → `{items, replace_from}`.
async fn slash(layer: Arc<SessionLayer>, _ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let text = opt_string(&p, "text")?.unwrap_or_default();
    if !text.starts_with('/') {
        return Ok(nothing());
    }
    // Étape « argument » : aucune commande n'a de valeurs à proposer ici.
    if let Some(i) = text.rfind(char::is_whitespace) {
        return Ok(json!({ "items": [], "replace_from": i + 1 }));
    }
    let profile = if p.get("session_id").is_none_or(Value::is_null) {
        DEFAULT_PROFILE.to_owned()
    } else {
        let s = layer.resolve(&p).await?;
        layer
            .store
            .get_session(&SessionId(s.stored_id))
            .await
            .map_or_else(|_| DEFAULT_PROFILE.to_owned(), |r| r.profile)
    };
    let cmds = match &layer.extensions {
        Some(e) => e.slash_commands(&profile).await,
        None => Vec::new(),
    };
    // Étape « nom » : `replace_from` 1, le texte proposé remplace ce qui suit le `/`.
    let typed = text.trim_start_matches('/').to_lowercase();
    let mut hits: Vec<_> = cmds
        .iter()
        .filter(|c| c.slug.to_lowercase().starts_with(&typed))
        .collect();
    hits.sort_by(|a, b| a.slug.cmp(&b.slug));
    hits.truncate(MAX_ITEMS);
    let items: Vec<Value> = hits
        .iter()
        .map(|c| {
            json!({
                "text": c.slug,
                "display": format!("/{}", c.slug),
                "meta": c.description,
                "kind": "skill",
            })
        })
        .collect();
    Ok(json!({ "items": items, "replace_from": 1 }))
}
