//! `tool_search` et `tool_call` : le catalogue des outils et le chargement paresseux.
//!
//! `tool_search` (lecture seule) cherche dans le catalogue des outils OFFERTS À LA SESSION (nom,
//! description, noms de paramètres : BM25 comme upstream, `tools/tool_search_catalog.py`) et décrit
//! des outils par leur nom, schéma complet des paramètres compris (MCP compris). `tool_call` appelle
//! un outil caché (`tools.lazy`) : le noyau envoie au modèle une liste étroite, les autres outils se
//! découvrent par `tool_search` et s'appellent par `tool_call`.
//!
//! DÉCISION : la liste d'outils envoyée au modèle ne CHANGE
//! JAMAIS en cours de conversation (le cache de prompt d'upstream est sacré). Au lieu d'ajouter les
//! outils chargés à la liste (même « seulement à la fin », cela invalide le préfixe mis en cache à
//! chaque chargement), on suit le pont d'upstream : `tool_call` fait passer l'appel par le MÊME
//! chemin qu'un appel imbriqué de `execute_code` (outil enregistré et offert à la session, arguments
//! requis, approbation et sa mémoire, plafonds, refus de `forbidden_nested`), avec une carte marquée
//! `via tool_call`. Rien n'est jamais retiré ni réordonné, car rien n'est jamais ajouté.
//!
//! `tool_call` n'ouvre pas de porte de plus : il n'accepte que les noms de `tools.lazy`, jamais un
//! outil du noyau, ni `tool_search` / `tool_call` eux-mêmes ; un outil MCP peut être paresseux (`mcp__…`).

use std::collections::HashMap;
use std::sync::Arc;

use neo_core::{ApprovalSpec, FrozenTool, Tool, ToolCtx, ToolOutput, LAZY_BRIDGE};
use neo_store::{SessionId, Store};
use serde_json::{json, Value};

use super::AgentLink;

pub const SEARCH_NAME: &str = "tool_search";
pub const CALL_NAME: &str = "tool_call";
const MAX_QUERIES: usize = 7;
const MAX_NAMES: usize = 10;
const MAX_QUERY_CHARS: usize = 200;
const DEFAULT_LIMIT: usize = 5;
const MAX_LIMIT: usize = 25;
/// Taille maximale de la réponse, en caractères.
const MAX_OUTPUT_CHARS: usize = 40_000;
const MAX_LISTING: usize = 200;

/// À quoi sert un outil caché par défaut : assez pour que le modèle pense à le chercher.
fn purpose(name: &str) -> &'static str {
    match name {
        "cronjob_manage" => "scheduled tasks and reminders",
        "session_search" => "past conversations",
        "send_message" => "a notification to the user",
        "skill_create" => "save a new skill",
        "skill_manage" => "edit or delete a skill",
        _ => "",
    }
}

/// Une entrée du catalogue d'une session.
#[derive(Debug, Clone)]
pub struct CatalogEntry {
    pub name: String,
    pub description: String,
    /// Le schéma `parameters` complet.
    pub parameters: Value,
    pub lazy: bool,
    tokens: Vec<String>,
}

// ------------------------------------------------------------------ recherche (BM25)

/// Mots en minuscules (lettres et chiffres), singulier approché : un `s` final est retiré des mots de
/// plus de trois lettres (`issues` trouve `create_issue`). Écart : pas de racinisation Snowball.
pub fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let w = w.to_lowercase();
            if w.chars().count() > 3 && w.ends_with('s') && !w.ends_with("ss") {
                w[..w.len() - 1].to_owned()
            } else {
                w
            }
        })
        .collect()
}

fn entry_text(name: &str, description: &str, params: &Value) -> String {
    let name = name
        .strip_prefix("mcp__")
        .unwrap_or(name)
        .replace(['_', '.', ':', '-'], " ");
    let props = params["properties"]
        .as_object()
        .map(|o| o.keys().cloned().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    format!("{name} {description} {props}")
}

/// Le catalogue d'une liste de définitions (`{"type":"function","function":{...}}`).
pub fn build_catalog(defs: &[Value], lazy: &[String]) -> Vec<CatalogEntry> {
    defs.iter()
        .filter_map(|d| {
            let f = d.get("function")?;
            let name = f["name"].as_str()?.to_owned();
            if LAZY_BRIDGE.contains(&name.as_str()) {
                return None;
            }
            let description = f["description"].as_str().unwrap_or("").to_owned();
            let parameters = f.get("parameters").cloned().unwrap_or_else(|| json!({}));
            Some(CatalogEntry {
                tokens: tokenize(&entry_text(&name, &description, &parameters)),
                lazy: lazy.contains(&name),
                name,
                description,
                parameters,
            })
        })
        .collect()
}

fn idf(df: usize, n: usize) -> f64 {
    (1.0 + (n as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln()
}

/// Les `limit` meilleures entrées pour `query` : le nom exact d'abord, puis BM25. Une entrée est
/// admise si elle porte le mot le plus RARE de la requête (celui qui nomme l'intention) et, pour une
/// requête d'au moins quatre mots présents dans le catalogue, au moins la moitié d'entre eux
/// (`_admitted` d'upstream). Un mot qu'aucun outil ne porte n'admet rien.
pub fn search(catalog: &[CatalogEntry], query: &str, limit: usize) -> Vec<usize> {
    let q = tokenize(query);
    if q.is_empty() || catalog.is_empty() || limit == 0 {
        return Vec::new();
    }
    let n = catalog.len();
    let mut df: HashMap<&str, usize> = HashMap::new();
    for e in catalog {
        let mut seen: Vec<&str> = e.tokens.iter().map(String::as_str).collect();
        seen.sort_unstable();
        seen.dedup();
        for t in seen {
            *df.entry(t).or_default() += 1;
        }
    }
    let avg = catalog.iter().map(|e| e.tokens.len()).sum::<usize>() as f64 / n as f64;
    let answerable: Vec<&String> = {
        let mut a: Vec<&String> = q.iter().filter(|t| df.contains_key(t.as_str())).collect();
        a.sort();
        a.dedup();
        a
    };
    let Some(gate) = q
        .iter()
        .max_by(|a, b| {
            let ia = idf(df.get(a.as_str()).copied().unwrap_or(0), n);
            let ib = idf(df.get(b.as_str()).copied().unwrap_or(0), n);
            ia.partial_cmp(&ib).unwrap_or(std::cmp::Ordering::Equal)
        })
        .cloned()
    else {
        return Vec::new();
    };
    let required = if answerable.len() < 4 {
        1
    } else {
        answerable.len().div_ceil(2)
    };
    let exact = query.trim().to_lowercase();
    let mut scored: Vec<(f64, usize)> = Vec::new();
    for (i, e) in catalog.iter().enumerate() {
        if e.name.to_lowercase() == exact {
            scored.push((f64::INFINITY, i));
            continue;
        }
        if !e.tokens.contains(&gate) {
            continue;
        }
        let have = answerable.iter().filter(|t| e.tokens.contains(t)).count();
        if have < required {
            continue;
        }
        let dl = e.tokens.len() as f64;
        let mut score = 0.0;
        for t in &q {
            let tf = e.tokens.iter().filter(|x| *x == t).count() as f64;
            let d = df.get(t.as_str()).copied().unwrap_or(0);
            if tf > 0.0 && d > 0 {
                score += idf(d, n) * tf * 2.5 / (tf + 1.5 * (0.25 + 0.75 * dl / avg.max(1.0)));
            }
        }
        scored.push((score, i));
    }
    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.cmp(&b.1))
    });
    scored.into_iter().take(limit).map(|(_, i)| i).collect()
}

fn first_sentence(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = flat
        .char_indices()
        .find(|&(i, c)| {
            matches!(c, '.' | '!' | '?')
                && flat[i + c.len_utf8()..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
        })
        .map_or(flat.len(), |(i, c)| i + c.len_utf8());
    let sentence = &flat[..end];
    if sentence.chars().count() <= max {
        return sentence.to_owned();
    }
    let mut t: String = sentence.chars().take(max).collect();
    if let Some(p) = t.rfind(' ') {
        t.truncate(p);
    }
    format!("{}…", t.trim_end_matches([',', ';', ':', ' ']))
}

fn required_of(parameters: &Value) -> Vec<String> {
    parameters["required"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn summary(e: &CatalogEntry) -> Value {
    json!({
        "name": e.name,
        "description": first_sentence(&e.description, 160),
        "lazy": e.lazy,
        "required": required_of(&e.parameters),
        "parameters": e.parameters["properties"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
    })
}

fn described(e: &CatalogEntry) -> Value {
    let mut v = json!({
        "name": e.name,
        "description": e.description.chars().take(2_000).collect::<String>(),
        "parameters": e.parameters,
        "lazy": e.lazy,
    });
    v["call"] = json!(if e.lazy {
        format!(
            "tool_call with name=\"{}\" and arguments matching `parameters`",
            e.name
        )
    } else {
        format!(
            "call `{}` directly: it is already in your tool list",
            e.name
        )
    });
    v
}

// ------------------------------------------------------------------ l'outil de catalogue

pub struct ToolSearchTool {
    store: Store,
    link: Arc<AgentLink>,
    lazy: Vec<String>,
}

impl ToolSearchTool {
    pub fn new(store: Store, link: Arc<AgentLink>, lazy: Vec<String>) -> ToolSearchTool {
        ToolSearchTool { store, link, lazy }
    }

    /// Les définitions des outils offerts à la session (enregistrés puis MCP gelés), dans l'ordre de la session.
    async fn session_defs(&self, session: &str) -> Result<(Vec<Value>, Vec<String>), String> {
        let rec = self
            .store
            .get_session(&SessionId(session.to_owned()))
            .await
            .map_err(|_| "the calling session could not be read".to_owned())?;
        let names: Vec<String> = serde_json::from_str(&rec.tools_json).unwrap_or_default();
        let agent = self.link.agent().ok_or("the tool catalog is unavailable")?;
        let mut defs = agent.tools().schemas_for(Some(&names));
        let frozen: Vec<FrozenTool> = serde_json::from_str(&rec.mcp_tools_json).unwrap_or_default();
        let mut lazy = self.lazy.clone();
        lazy.extend(
            frozen
                .iter()
                .filter(|t| t.deferred)
                .filter_map(|t| t.name().map(str::to_owned)),
        );
        defs.extend(frozen.into_iter().map(|t| t.definition));
        Ok((defs, lazy))
    }
}

fn str_list(a: &Value, k: &str, max: usize, what: &str) -> Result<Vec<String>, String> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(s)) => Ok(vec![s.clone()]),
        Some(Value::Array(items)) => {
            if items.len() > max {
                return Err(format!("too many {what}: at most {max} per call"));
            }
            items
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| format!("invalid arguments: `{k}` holds strings"))
                })
                .collect()
        }
        Some(_) => Err(format!(
            "invalid arguments: `{k}` must be a string or a list of strings"
        )),
    }
}

#[async_trait::async_trait]
impl Tool for ToolSearchTool {
    fn name(&self) -> &str {
        SEARCH_NAME
    }

    fn schema(&self) -> Value {
        let hidden = if self.lazy.is_empty() {
            String::new()
        } else {
            format!(
                " Tools hidden from your list (call them with `tool_call`): {}.",
                self.lazy
                    .iter()
                    .map(|n| match purpose(n) {
                        "" => n.clone(),
                        p => format!("{n} ({p})"),
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        json!({
            "name": SEARCH_NAME,
            "description": format!(
                "Search the catalog of the tools available to this session (name, description, parameters; MCP \
                 tools included) and describe tools by name with their full parameter schema. `queries` (or \
                 `query`) = words describing what you need; `names` = tools to describe. With neither, lists the \
                 catalog. Read-only. A tool marked `lazy` is not in your tool list: run it with `tool_call`.{hidden}"
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "One search."},
                    "queries": {"type": "array", "items": {"type": "string"}, "description": "Up to 7 searches."},
                    "names": {"type": "array", "items": {"type": "string"}, "description": "Up to 10 tool names to describe in full."},
                    "limit": {"type": "integer", "description": "Matches per search, 1 to 25 (default 5)."}
                },
                "required": [],
                "additionalProperties": false
            }
        })
    }

    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let Some(obj) = args.as_object() else {
            return Err("invalid arguments: the arguments must be a JSON object".into());
        };
        if let Some(k) = obj
            .keys()
            .find(|k| !["query", "queries", "names", "limit"].contains(&k.as_str()))
        {
            return Err(format!(
                "invalid arguments: unknown argument `{}`",
                k.chars().take(40).collect::<String>()
            ));
        }
        let mut queries = str_list(&args, "queries", MAX_QUERIES, "queries")?;
        queries.extend(str_list(&args, "query", MAX_QUERIES, "queries")?);
        if queries.len() > MAX_QUERIES {
            return Err(format!("too many queries: at most {MAX_QUERIES} per call"));
        }
        let names = str_list(&args, "names", MAX_NAMES, "names")?;
        let limit = args
            .get("limit")
            .and_then(Value::as_i64)
            .map_or(DEFAULT_LIMIT, |n| n.clamp(1, MAX_LIMIT as i64) as usize);
        for q in &queries {
            if q.trim().is_empty() {
                return Err("invalid arguments: a query is empty".into());
            }
            if q.chars().count() > MAX_QUERY_CHARS {
                return Err(format!(
                    "a query is too long (at most {MAX_QUERY_CHARS} characters)"
                ));
            }
        }
        let (defs, lazy) = self.session_defs(&ctx.session_id).await?;
        let catalog = build_catalog(&defs, &lazy);
        let mut out = json!({"catalog_size": catalog.len()});
        if queries.is_empty() && names.is_empty() {
            let rows: Vec<Value> = catalog.iter().take(MAX_LISTING).map(summary).collect();
            out["tools"] = json!(rows);
            out["truncated"] = json!(catalog.len() > MAX_LISTING);
        }
        if !queries.is_empty() {
            let groups: Vec<Value> = queries
                .iter()
                .map(|q| {
                    let hits = search(&catalog, q, limit);
                    let mut g = json!({
                        "query": q,
                        "matches": hits.iter().map(|&i| summary(&catalog[i])).collect::<Vec<_>>(),
                    });
                    if hits.is_empty() {
                        g["hint"] = json!("No tool matches: try fewer or different words, or list the catalog (no arguments).");
                    }
                    g
                })
                .collect();
            out["results"] = json!(groups);
        }
        if !names.is_empty() {
            let mut shown = Vec::new();
            let mut missing = Vec::new();
            let mut used = out.to_string().len();
            let mut omitted = Vec::new();
            let mut seen: Vec<&str> = Vec::new();
            for n in &names {
                if seen.contains(&n.as_str()) {
                    continue;
                }
                seen.push(n);
                match catalog.iter().find(|e| e.name == *n) {
                    Some(e) => {
                        let d = described(e);
                        let size = d.to_string().len();
                        if used + size > MAX_OUTPUT_CHARS && !shown.is_empty() {
                            omitted.push(n.clone());
                        } else {
                            used += size;
                            shown.push(d);
                        }
                    }
                    None => missing.push(n.clone()),
                }
            }
            out["described"] = json!(shown);
            if !missing.is_empty() {
                out["not_found"] = json!(missing);
            }
            if !omitted.is_empty() {
                out["omitted"] = json!(omitted);
                out["note"] =
                    json!("the answer is size-bounded: ask for the omitted names in another call");
            }
        }
        Ok(ToolOutput {
            content: out.to_string(),
            truncated: false,
        })
    }
}

// ------------------------------------------------------------------ le pont d'appel

pub struct ToolCallTool {
    lazy: Vec<String>,
}

impl ToolCallTool {
    pub fn new(lazy: Vec<String>) -> ToolCallTool {
        ToolCallTool { lazy }
    }

    /// `(nom, arguments)` d'un appel, ou le refus.
    fn target(&self, args: &Value) -> Result<(String, Value), String> {
        let Some(obj) = args.as_object() else {
            return Err("invalid arguments: the arguments must be a JSON object".into());
        };
        if let Some(k) = obj
            .keys()
            .find(|k| !["name", "arguments"].contains(&k.as_str()))
        {
            return Err(format!(
                "invalid arguments: unknown argument `{}`",
                k.chars().take(40).collect::<String>()
            ));
        }
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .ok_or("invalid arguments: `name` is required")?;
        if LAZY_BRIDGE.contains(&name) {
            return Err("tool_call cannot call the bridge tools themselves".into());
        }
        // An MCP name is resolved in the session's frozen set by the core, with its own card.
        if !name.starts_with("mcp__") && !self.lazy.iter().any(|l| l == name) {
            return Err(format!(
                "`{}` is not a lazy tool: call it directly if it is in your tool list, or look it up \
                 with tool_search",
                name.chars().take(64).collect::<String>()
            ));
        }
        let inner = match obj.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(v @ Value::Object(_)) => v.clone(),
            // Some models send the arguments as JSON text: read it, never anything else.
            Some(Value::String(s)) if s.trim().is_empty() => json!({}),
            Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
                Ok(v @ Value::Object(_)) => v,
                _ => return Err("invalid arguments: `arguments` must be a JSON object".into()),
            },
            Some(_) => return Err("invalid arguments: `arguments` must be a JSON object".into()),
        };
        Ok((name.to_owned(), inner))
    }
}

#[async_trait::async_trait]
impl Tool for ToolCallTool {
    fn name(&self) -> &str {
        CALL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": CALL_NAME,
            "description": format!(
                "Run a tool that is hidden from your tool list (see `tool_search`, which tells which tools are \
                 `lazy` and describes their parameters). Same approvals and same refusals as calling the tool \
                 directly. Only the MCP tools of this session{}.",
                if self.lazy.is_empty() {
                    String::new()
                } else {
                    format!(" and: {}", self.lazy.join(", "))
                }
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "The lazy tool to run."},
                    "arguments": {"type": "object", "description": "Its arguments, as described by tool_search."}
                },
                "required": ["name"],
                "additionalProperties": false
            }
        })
    }

    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        // The target's own card is asked by the nested call (marked `via tool_call`).
        None
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let (name, inner) = self.target(&args)?;
        let Some(host) = ctx.host.clone() else {
            return Err("tool_call is not available here".into());
        };
        host.call_nested(&ctx.session_id, &name, inner, &ctx.cancel)
            .await
    }
}
