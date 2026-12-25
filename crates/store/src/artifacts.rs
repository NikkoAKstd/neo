//! Artefacts (tables `artifacts` et `artifact_versions`, migration 78) : les livrables autonomes que l'agent
//! produit (document Markdown, page HTML, image SVG, code, texte), versionnés. Chaque écriture ajoute une
//! version entière ; la ligne d'en-tête garde le titre, le type, la dernière version et sa taille.
//!
//! Le store ne juge pas le contenu (c'est une donnée, jamais interprétée) : il borne la taille, le titre et le
//! nombre de versions gardées, et vérifie le type.

use ring::rand::{SecureRandom, SystemRandom};
use serde::Serialize;

use crate::sessions::now_ms;
use crate::sql::{params, OptionalExtension};
use crate::{Result, Store, StoreError};

/// Types d'artefact reconnus (ce que l'interface sait afficher).
pub const ARTIFACT_KINDS: [&str; 8] = [
    "markdown",
    "html",
    "svg",
    "code",
    "text",
    "diagram",
    "mermaid",
    "excalidraw",
];
/// Qui peut modifier un artefact : son propriétaire (et les administrateurs), ou tous ceux qui le voient.
pub const EDITABLE_BY: [&str; 2] = ["owner", "anyone"];
/// Une écriture du Studio de moins de ce délai (ms) remplace la version précédente du Studio au lieu d'en
/// ajouter une : l'enregistrement automatique ne doit pas épuiser les 50 versions gardées.
pub const COALESCE_WINDOW_MS: i64 = 10 * 60 * 1000;
/// Plus gros aperçu (base64 d'un PNG).
pub const MAX_PREVIEW_B64: usize = 700 * 1024;
/// Types qui ne portent pas de contenu mais RENVOIENT à un fichier de l'espace de travail de la session
/// (`/workspace/<session>/videos/x.mp4`) : la vidéo ou l'image générée. Créés par le serveur
/// (`video_generate`, `image_generate`), jamais écrits ni modifiés à la main.
pub const ARTIFACT_MEDIA_KINDS: [&str; 2] = ["video", "image"];
/// Le type est-il un renvoi à un fichier (vidéo, image) ?
pub fn is_media_kind(kind: &str) -> bool {
    ARTIFACT_MEDIA_KINDS.contains(&kind)
}
/// Taille maximale d'une version (octets).
pub const MAX_ARTIFACT_BYTES: usize = 1024 * 1024;
/// Titre le plus long (caractères).
pub const MAX_ARTIFACT_TITLE: usize = 200;
/// Versions gardées par artefact (les plus anciennes partent).
pub const MAX_ARTIFACT_VERSIONS: i64 = 50;
/// Plus longue note de version (caractères).
const MAX_NOTE: usize = 300;
/// Plus long identifiant de langage (`code`).
const MAX_LANGUAGE: usize = 32;

/// L'en-tête d'un artefact (sans contenu).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Artifact {
    pub id: String,
    pub profile: String,
    pub owner: Option<String>,
    pub session_id: Option<String>,
    pub title: String,
    pub kind: String,
    pub language: String,
    pub version: i64,
    pub size: i64,
    /// Millisecondes Unix.
    pub created_at: i64,
    pub updated_at: i64,
    /// Dossier d'artefacts (un seul niveau) ; `None` : à la racine.
    pub folder_id: Option<String>,
    /// Projet auquel l'artefact est rattaché ; `None` : aucun.
    pub project_id: Option<String>,
    /// Qui peut le modifier : `owner` ou `anyone` (voir [`EDITABLE_BY`]).
    pub editable_by: String,
}

/// Options d'une écriture (le Studio).
#[derive(Debug, Clone, Copy, Default)]
pub struct WriteOpts<'a> {
    /// La version sur laquelle l'auteur a travaillé ; une autre version courante donne un conflit.
    pub base_version: Option<i64>,
    /// Écriture du Studio : fusionnable avec la précédente écriture du Studio (voir [`COALESCE_WINDOW_MS`]).
    pub studio: bool,
    /// Aperçu PNG (base64) de ce contenu.
    pub preview: Option<&'a str>,
}

/// Un dossier d'artefacts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArtifactFolder {
    pub id: String,
    pub profile: String,
    pub owner: Option<String>,
    pub name: String,
    pub created_at: i64,
    /// Artefacts qu'il contient.
    pub count: i64,
}

/// Où ranger un artefact : `None` laisse le champ, `Some(None)` le vide, `Some(Some(id))` le fixe.
#[derive(Debug, Clone, Default)]
pub struct ArtifactPlacement {
    pub folder_id: Option<Option<String>>,
    pub project_id: Option<Option<String>>,
}

/// Une version : son numéro, son contenu et qui l'a écrite (`agent` ou `user`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArtifactVersion {
    pub version: i64,
    pub content: String,
    pub note: String,
    pub author: String,
    pub created_at: i64,
}

/// L'en-tête d'une version (la liste de l'historique, sans contenu).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArtifactVersionInfo {
    pub version: i64,
    pub note: String,
    pub author: String,
    pub size: i64,
    pub created_at: i64,
}

/// Un nouvel artefact.
#[derive(Debug, Clone, Default)]
pub struct NewArtifact {
    pub profile: String,
    pub owner: Option<String>,
    pub session_id: Option<String>,
    pub title: String,
    pub kind: String,
    pub language: String,
    pub content: String,
}

/// Les filtres de la liste. `owner` : seulement les artefacts de ce login (cloisonnement), plus ceux sans
/// propriétaire (créés par le serveur).
#[derive(Debug, Clone, Default)]
pub struct ArtifactQuery {
    pub profile: Option<String>,
    pub owner: Option<String>,
    pub session_id: Option<String>,
    pub kind: Option<String>,
    pub text: Option<String>,
    /// Identifiant, ou [`NONE_FILTER`] pour « sans dossier ».
    pub folder_id: Option<String>,
    /// Identifiant, ou [`NONE_FILTER`] pour « sans projet ».
    pub project_id: Option<String>,
    pub limit: u32,
}

/// Valeur de filtre « aucun » (artefacts sans dossier / sans projet).
pub const NONE_FILTER: &str = "-";
/// Dossiers d'artefacts au plus par profil et propriétaire.
pub const MAX_ARTIFACT_FOLDERS: i64 = 200;
/// Nom de dossier le plus long (caractères).
pub const MAX_FOLDER_NAME: usize = 60;

fn new_id() -> String {
    let mut b = [0u8; 8];
    SystemRandom::new()
        .fill(&mut b)
        .expect("system random source");
    format!(
        "art_{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    )
}

/// Un identifiant de la forme que [`Store::artifact_create`] donne (vérifié avant toute requête).
pub fn valid_artifact_id(id: &str) -> bool {
    id.len() == 20 && id.starts_with("art_") && id[4..].bytes().all(|b| b.is_ascii_hexdigit())
}

fn clean_title(t: &str) -> Result<String> {
    let t: String = t
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_ARTIFACT_TITLE)
        .collect();
    if t.is_empty() {
        return Err(StoreError::InvalidContent("title is required".into()));
    }
    Ok(t)
}

/// Le renvoi d'un artefact vidéo ou image : un chemin `/workspace/<session>/<dossier>/<fichier>` sans `..`,
/// ni caractère de contrôle, ni `\`.
fn check_media_ref(content: &str) -> Result<()> {
    let ok = content.len() <= 512
        && content.starts_with("/workspace/")
        && !content.chars().any(|c| c.is_control() || c == '\\')
        && content
            .split('/')
            .skip(1)
            .all(|s| !s.is_empty() && s != "." && s != "..")
        && content.split('/').count() >= 4;
    if ok {
        Ok(())
    } else {
        Err(StoreError::InvalidContent(
            "a video or image artifact must point to a file of the session workspace".into(),
        ))
    }
}

fn check_kind(kind: &str) -> Result<()> {
    if ARTIFACT_KINDS.contains(&kind) || is_media_kind(kind) {
        Ok(())
    } else {
        Err(StoreError::InvalidContent(format!(
            "kind must be one of: {}",
            ARTIFACT_KINDS.join(", ")
        )))
    }
}

/// Un diagramme draw.io : du XML bien formé dont la racine est `mxfile` (ou `mxGraphModel`), sans déclaration
/// de type de document (donc sans entité).
fn check_diagram(content: &str) -> Result<()> {
    let bad = |m: &str| StoreError::InvalidContent(format!("a diagram must be draw.io XML: {m}"));
    // A strict parser: draw.io refuses to open a file that is not well-formed (glued or unquoted attributes,
    // a bare `<`), and the person only finds out in the Studio.
    let doc = roxmltree::Document::parse(content).map_err(|e| match e {
        roxmltree::Error::DtdDetected => bad("a DOCTYPE is not allowed"),
        e => bad(&format!("not well-formed ({e})")),
    })?;
    match doc.root_element().tag_name().name() {
        "mxfile" | "mxGraphModel" => Ok(()),
        _ => Err(bad("the root element must be <mxfile>")),
    }
}

/// Ce sans quoi un élément reste invisible : des coordonnées (sinon la vue se calcule en `NaN` et la scène
/// entière est blanche), les `points` d'un trait, et un libellé porté par un élément `text` à lui.
fn check_excalidraw_element(kind: &str, e: &serde_json::Value) -> Result<()> {
    let bad = |m: &str| {
        Err(StoreError::InvalidContent(format!(
            "excalidraw {kind} element: {m}"
        )))
    };
    let number = |k: &str| e.get(k).is_some_and(|v| v.is_number());
    if !number("x") || !number("y") {
        return bad("\"x\" and \"y\" must be numbers");
    }
    let min = match kind {
        "arrow" | "line" => 2,
        "freedraw" => 1,
        _ => 0,
    };
    let pair = |p: &serde_json::Value| {
        p.as_array()
            .is_some_and(|p| p.len() == 2 && p.iter().all(|n| n.is_number()))
    };
    if min > 0
        && !e
            .get("points")
            .and_then(|p| p.as_array())
            .is_some_and(|p| p.len() >= min && p.iter().all(pair))
    {
        return bad(
            "\"points\" must list [dx, dy] pairs relative to x, y, such as [[0,0],[100,0]]",
        );
    }
    let has_text = e.get("text").is_some_and(|t| t.is_string());
    match (kind == "text", has_text) {
        (true, false) => bad("\"text\" must be a string"),
        (false, true) => bad("a label is a separate \"text\" element placed over the shape"),
        _ => Ok(()),
    }
}

/// Les types d'éléments qu'Excalidraw 0.17 sait dessiner.
const EXCALIDRAW_ELEMENTS: [&str; 13] = [
    "rectangle",
    "diamond",
    "ellipse",
    "arrow",
    "line",
    "freedraw",
    "text",
    "image",
    "frame",
    "magicframe",
    "iframe",
    "embeddable",
    "selection",
];

/// Une scène Excalidraw : un objet JSON `{"type":"excalidraw", "elements":[…], …}`.
fn check_excalidraw(content: &str) -> Result<()> {
    let bad =
        |m: &str| StoreError::InvalidContent(format!("an excalidraw scene must be JSON: {m}"));
    let v: serde_json::Value = serde_json::from_str(content).map_err(|_| bad("not valid JSON"))?;
    if v.get("type").and_then(|t| t.as_str()) != Some("excalidraw") {
        return Err(bad("\"type\" must be \"excalidraw\""));
    }
    let Some(elements) = v.get("elements").and_then(|e| e.as_array()) else {
        return Err(bad("\"elements\" must be an array"));
    };
    // Excalidraw drops an element of a type it does not know without a word: the scene would open empty.
    for e in elements {
        let kind = e.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if !EXCALIDRAW_ELEMENTS.contains(&kind) {
            return Err(StoreError::InvalidContent(format!(
                "unknown excalidraw element type {kind:?}: use one of {}",
                EXCALIDRAW_ELEMENTS.join(", ")
            )));
        }
        check_excalidraw_element(kind, e)?;
    }
    Ok(())
}

/// Les règles propres à chaque type.
fn check_content(kind: &str, content: &str) -> Result<()> {
    match kind {
        "diagram" => check_diagram(content)?,
        "excalidraw" => check_excalidraw(content)?,
        "mermaid" if content.trim().is_empty() => {
            return Err(StoreError::InvalidContent(
                "a mermaid diagram cannot be empty".into(),
            ))
        }
        _ => {}
    }
    Ok(())
}

/// Un aperçu : du base64 (alphabet standard) de taille bornée ; que ce soit bien un PNG est jugé par l'appelant.
fn check_preview(p: &str) -> Result<()> {
    if p.len() > MAX_PREVIEW_B64 {
        return Err(StoreError::TooLarge {
            size: p.len(),
            max: MAX_PREVIEW_B64,
        });
    }
    if !p
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    {
        return Err(StoreError::InvalidContent(
            "the preview must be base64".into(),
        ));
    }
    Ok(())
}

fn check_size(content: &str) -> Result<()> {
    if content.len() > MAX_ARTIFACT_BYTES {
        return Err(StoreError::TooLarge {
            size: content.len(),
            max: MAX_ARTIFACT_BYTES,
        });
    }
    Ok(())
}

fn clean_language(l: &str) -> String {
    l.trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '#' | '-' | '_' | '.'))
        .take(MAX_LANGUAGE)
        .collect()
}

fn note(n: &str) -> String {
    n.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NOTE)
        .collect::<String>()
        .trim()
        .to_owned()
}

const HEAD: &str = "id, profile, owner, session_id, title, kind, language, version, size, created_at, updated_at, folder_id, project_id, editable_by";

fn row(r: &crate::sql::Row<'_>) -> crate::sql::Result<Artifact> {
    Ok(Artifact {
        id: r.get(0)?,
        profile: r.get(1)?,
        owner: r.get(2)?,
        session_id: r.get(3)?,
        title: r.get(4)?,
        kind: r.get(5)?,
        language: r.get(6)?,
        version: r.get(7)?,
        size: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
        folder_id: r.get(11)?,
        project_id: r.get(12)?,
        editable_by: r.get(13)?,
    })
}

fn clean_folder_name(n: &str) -> Result<String> {
    let n: String = n
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_FOLDER_NAME)
        .collect();
    if n.is_empty() {
        return Err(StoreError::InvalidContent("name is required".into()));
    }
    Ok(n)
}

/// Un identifiant de dossier (`afd_` et 16 chiffres hexadécimaux).
pub fn valid_folder_id(id: &str) -> bool {
    id.len() == 20 && id.starts_with("afd_") && id[4..].bytes().all(|b| b.is_ascii_hexdigit())
}

fn new_folder_id() -> String {
    let mut b = [0u8; 8];
    SystemRandom::new()
        .fill(&mut b)
        .expect("system random source");
    format!(
        "afd_{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    )
}

fn folder_row(r: &crate::sql::Row<'_>) -> crate::sql::Result<ArtifactFolder> {
    Ok(ArtifactFolder {
        id: r.get(0)?,
        profile: r.get(1)?,
        owner: r.get(2)?,
        name: r.get(3)?,
        created_at: r.get(4)?,
        count: r.get(5)?,
    })
}

const FOLDER_SELECT: &str = "SELECT f.id, f.profile, f.owner, f.name, f.created_at, \
     (SELECT COUNT(*) FROM artifacts a WHERE a.folder_id = f.id) FROM artifact_folders f";

fn head(conn: &crate::sql::Connection, id: &str) -> Result<Artifact> {
    conn.query_row(
        &format!("SELECT {HEAD} FROM artifacts WHERE id = ?1"),
        params![id],
        row,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound(format!("artifact {id}")))
}

impl Store {
    /// Crée un artefact (version 1). Une session inconnue est rattachée à aucune conversation.
    pub async fn artifact_create(&self, new: NewArtifact) -> Result<Artifact> {
        let title = clean_title(&new.title)?;
        check_kind(&new.kind)?;
        if is_media_kind(&new.kind) {
            check_media_ref(&new.content)?;
        }
        check_size(&new.content)?;
        check_content(&new.kind, &new.content)?;
        let language = clean_language(&new.language);
        let id = new_id();
        let now = now_ms();
        let size = new.content.len() as i64;
        self.write(move |conn| {
            // Une session disparue entre-temps : l'artefact reste, sans conversation d'origine.
            let session = match &new.session_id {
                Some(s) => conn
                    .query_row("SELECT id FROM sessions WHERE id = ?1", params![s], |r| {
                        r.get::<_, String>(0)
                    })
                    .optional()?,
                None => None,
            };
            conn.execute(
                "INSERT INTO artifacts (id, profile, owner, session_id, title, kind, language, version, size, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?9, ?9)",
                params![id, new.profile, new.owner, session, title, new.kind, language, size, now],
            )?;
            conn.execute(
                "INSERT INTO artifact_versions (artifact_id, version, content, note, author, created_at) \
                 VALUES (?1, 1, ?2, '', 'agent', ?3)",
                params![id, new.content, now],
            )?;
            head(conn, &id)
        })
        .await
    }

    /// Ajoute une version (contenu entier). `author` : `agent` ou `user`. Un contenu identique à la dernière
    /// version n'en crée pas de nouvelle.
    pub async fn artifact_write(
        &self,
        id: &str,
        content: &str,
        note_text: &str,
        author: &str,
    ) -> Result<Artifact> {
        self.artifact_write_with(id, content, note_text, author, WriteOpts::default())
            .await
    }

    /// [`Store::artifact_write`] avec les options du Studio : conflit si `base_version` n'est plus la version
    /// courante (`StoreError::Conflict`), fusion avec la dernière écriture du Studio, aperçu.
    pub async fn artifact_write_with(
        &self,
        id: &str,
        content: &str,
        note_text: &str,
        author: &str,
        opts: WriteOpts<'_>,
    ) -> Result<Artifact> {
        check_size(content)?;
        if let Some(p) = opts.preview {
            check_preview(p)?;
        }
        let (id, content, note_text) = (id.to_owned(), content.to_owned(), note(note_text));
        let author = if author == "user" { "user" } else { "agent" };
        let (base, studio) = (opts.base_version, opts.studio && author == "user");
        let preview = opts.preview.map(str::to_owned);
        let now = now_ms();
        self.write(move |conn| {
            let cur = head(conn, &id)?;
            let media = is_media_kind(&cur.kind);
            if media && !studio {
                return Err(StoreError::InvalidContent(
                    "a video or image artifact points to a file: only the Studio can point it to a new one"
                        .into(),
                ));
            }
            if media {
                check_media_ref(&content)?;
            } else {
                check_content(&cur.kind, &content)?;
            }
            if let Some(b) = base {
                if b != cur.version {
                    return Err(StoreError::Conflict(format!(
                        "the artifact is now at version {} (you edited version {b})",
                        cur.version
                    )));
                }
            }
            let last: Option<(String, String, i64, i64)> = conn
                .query_row(
                    "SELECT content, author, studio, created_at FROM artifact_versions WHERE artifact_id = ?1 AND version = ?2",
                    params![id, cur.version],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            // Une version d'un média garde son fichier : on ne quitte jamais l'espace de travail de la session.
            if media {
                let session = |p: &str| p.split('/').nth(2).map(str::to_owned);
                if last.as_ref().and_then(|l| session(&l.0)) != session(&content) {
                    return Err(StoreError::InvalidContent(
                        "the new file must be in the same workspace as the artifact".into(),
                    ));
                }
            }
            if last.as_ref().map(|l| l.0.as_str()) == Some(content.as_str()) {
                if let Some(p) = &preview {
                    conn.execute(
                        "UPDATE artifact_versions SET preview = ?3 WHERE artifact_id = ?1 AND version = ?2",
                        params![id, cur.version, p],
                    )?;
                }
                return Ok(cur);
            }
            let merge = studio
                && !media
                && cur.version > 1
                && last
                    .as_ref()
                    .is_some_and(|l| l.1 == "user" && l.2 == 1 && now - l.3 < COALESCE_WINDOW_MS);
            let p = preview.unwrap_or_default();
            if merge {
                conn.execute(
                    "UPDATE artifact_versions SET content = ?3, note = ?4, created_at = ?5, preview = ?6 \
                     WHERE artifact_id = ?1 AND version = ?2",
                    params![id, cur.version, content, note_text, now, p],
                )?;
                conn.execute(
                    "UPDATE artifacts SET size = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, content.len() as i64, now],
                )?;
                return head(conn, &id);
            }
            let next = cur.version + 1;
            conn.execute(
                "INSERT INTO artifact_versions (artifact_id, version, content, note, author, created_at, studio, preview) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![id, next, content, note_text, author, now, i64::from(studio), p],
            )?;
            conn.execute(
                "UPDATE artifacts SET version = ?2, size = ?3, updated_at = ?4 WHERE id = ?1",
                params![id, next, content.len() as i64, now],
            )?;
            conn.execute(
                "DELETE FROM artifact_versions WHERE artifact_id = ?1 AND version <= ?2",
                params![id, next - MAX_ARTIFACT_VERSIONS],
            )?;
            head(conn, &id)
        })
        .await
    }

    /// Règle qui peut modifier l'artefact (`owner` ou `anyone`).
    pub async fn artifact_set_editable(&self, id: &str, editable_by: &str) -> Result<Artifact> {
        if !EDITABLE_BY.contains(&editable_by) {
            return Err(StoreError::InvalidContent(format!(
                "editable_by must be one of: {}",
                EDITABLE_BY.join(", ")
            )));
        }
        let (id, v) = (id.to_owned(), editable_by.to_owned());
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE artifacts SET editable_by = ?2 WHERE id = ?1",
                params![id, v],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("artifact {id}")));
            }
            head(conn, &id)
        })
        .await
    }

    /// Range l'aperçu PNG (base64) de la version `version`, si c'est encore la version courante.
    pub async fn artifact_set_preview(
        &self,
        id: &str,
        version: i64,
        preview_b64: &str,
    ) -> Result<()> {
        check_preview(preview_b64)?;
        let (id, p) = (id.to_owned(), preview_b64.to_owned());
        self.write(move |conn| {
            let cur = head(conn, &id)?;
            if cur.version != version {
                return Err(StoreError::Conflict(format!(
                    "the artifact is now at version {}",
                    cur.version
                )));
            }
            conn.execute(
                "UPDATE artifact_versions SET preview = ?3 WHERE artifact_id = ?1 AND version = ?2",
                params![id, version, p],
            )?;
            Ok(())
        })
        .await
    }

    /// L'aperçu (base64) de la version courante, s'il existe.
    pub async fn artifact_preview(&self, id: &str) -> Result<Option<String>> {
        let id = id.to_owned();
        self.read(move |conn| {
            let cur = head(conn, &id)?;
            let p: Option<String> = conn
                .query_row(
                    "SELECT preview FROM artifact_versions WHERE artifact_id = ?1 AND version = ?2",
                    params![id, cur.version],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(p.filter(|p| !p.is_empty()))
        })
        .await
    }

    /// L'en-tête d'un artefact.
    pub async fn artifact_get(&self, id: &str) -> Result<Artifact> {
        let id = id.to_owned();
        self.read(move |conn| head(conn, &id)).await
    }

    /// Le profil et le propriétaire d'un artefact image ou vidéo (une de ses versions) qui renvoie à ce chemin
    /// `/workspace/<session>/…` : ce qui permet de lire le fichier quand la session a été supprimée (l'artefact lui
    /// survit, le fichier reste dans l'espace de travail du profil).
    pub async fn media_artifact_owner(
        &self,
        path: &str,
    ) -> Result<Option<(String, Option<String>)>> {
        let path = path.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT a.profile, a.owner FROM artifact_versions v JOIN artifacts a ON a.id = v.artifact_id \
                     WHERE a.kind IN ('image', 'video') AND v.content = ?1 LIMIT 1",
                    params![path],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
                )
                .optional()?)
        })
        .await
    }

    /// Comme [`Store::media_artifact_owner`], pour ce que le Studio tire d'un média et écrit à côté de lui :
    /// `<dir><stem>` est le fichier d'origine sans son extension (`<dir>` se termine par `/`).
    pub async fn media_artifact_owner_of_stem(
        &self,
        dir: &str,
        stem: &str,
    ) -> Result<Option<(String, Option<String>)>> {
        let base: String = format!("{dir}{stem}")
            .chars()
            .flat_map(|c| {
                matches!(c, '%' | '_' | '\\')
                    .then_some('\\')
                    .into_iter()
                    .chain([c])
            })
            .collect();
        let likes = [
            format!("{base}.%"),
            format!("{base}-edit-%"),
            format!("{base}-cut-%"),
        ];
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT a.profile, a.owner FROM artifact_versions v JOIN artifacts a ON a.id = v.artifact_id \
                     WHERE a.kind IN ('image', 'video') AND (v.content LIKE ?1 ESCAPE '\\' \
                     OR v.content LIKE ?2 ESCAPE '\\' OR v.content LIKE ?3 ESCAPE '\\') LIMIT 1",
                    params![likes[0], likes[1], likes[2]],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
                )
                .optional()?)
        })
        .await
    }

    /// Une version (la dernière quand `version` est `None`).
    pub async fn artifact_version(
        &self,
        id: &str,
        version: Option<i64>,
    ) -> Result<ArtifactVersion> {
        let id = id.to_owned();
        self.read(move |conn| {
            let v = match version {
                Some(v) => v,
                None => head(conn, &id)?.version,
            };
            conn.query_row(
                "SELECT version, content, note, author, created_at FROM artifact_versions \
                 WHERE artifact_id = ?1 AND version = ?2",
                params![id, v],
                |r| {
                    Ok(ArtifactVersion {
                        version: r.get(0)?,
                        content: r.get(1)?,
                        note: r.get(2)?,
                        author: r.get(3)?,
                        created_at: r.get(4)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("artifact {id} version {v}")))
        })
        .await
    }

    /// L'historique d'un artefact, de la plus récente à la plus ancienne version.
    pub async fn artifact_versions(&self, id: &str) -> Result<Vec<ArtifactVersionInfo>> {
        let id = id.to_owned();
        self.read(move |conn| {
            head(conn, &id)?;
            let mut stmt = conn.prepare(
                "SELECT version, note, author, LENGTH(content), created_at FROM artifact_versions \
                 WHERE artifact_id = ?1 ORDER BY version DESC",
            )?;
            let rows = stmt
                .query_map(params![id], |r| {
                    Ok(ArtifactVersionInfo {
                        version: r.get(0)?,
                        note: r.get(1)?,
                        author: r.get(2)?,
                        size: r.get(3)?,
                        created_at: r.get(4)?,
                    })
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Les artefacts, du plus récemment modifié au plus ancien.
    pub async fn artifact_list(&self, q: ArtifactQuery) -> Result<Vec<Artifact>> {
        let limit = i64::from(q.limit.clamp(1, 500));
        let text = q
            .text
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .map(|t| {
                let esc = t
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_");
                format!("%{esc}%")
            });
        self.read(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {HEAD} FROM artifacts \
                 WHERE (?1 IS NULL OR profile = ?1) \
                 AND (?2 IS NULL OR owner IS NULL OR LOWER(owner) = LOWER(?2)) \
                 AND (?3 IS NULL OR session_id = ?3) \
                 AND (?4 IS NULL OR kind = ?4) \
                 AND (?5 IS NULL OR title LIKE ?5 ESCAPE '\\') \
                 AND (?7 IS NULL OR (?7 = '-' AND folder_id IS NULL) OR folder_id = ?7) \
                 AND (?8 IS NULL OR (?8 = '-' AND project_id IS NULL) OR project_id = ?8) \
                 ORDER BY updated_at DESC, id LIMIT ?6"
            ))?;
            let rows = stmt
                .query_map(
                    params![
                        q.profile,
                        q.owner,
                        q.session_id,
                        q.kind,
                        text,
                        limit,
                        q.folder_id,
                        q.project_id
                    ],
                    row,
                )?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Renomme un artefact.
    pub async fn artifact_rename(&self, id: &str, title: &str) -> Result<Artifact> {
        let title = clean_title(title)?;
        let id = id.to_owned();
        let now = now_ms();
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE artifacts SET title = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, title, now],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("artifact {id}")));
            }
            head(conn, &id)
        })
        .await
    }

    /// Supprime un artefact et toutes ses versions. `false` : il n'existait pas.
    pub async fn artifact_delete(&self, id: &str) -> Result<bool> {
        let id = id.to_owned();
        self.write(move |conn| {
            conn.execute(
                "DELETE FROM artifact_versions WHERE artifact_id = ?1",
                params![id],
            )?;
            Ok(conn.execute("DELETE FROM artifacts WHERE id = ?1", params![id])? > 0)
        })
        .await
    }

    /// Range un artefact : dossier et/ou projet. Le dossier doit être du même profil que l'artefact ; le
    /// projet est jugé par l'appelant (visibilité), le store ne vérifie que son existence.
    pub async fn artifact_place(&self, id: &str, place: ArtifactPlacement) -> Result<Artifact> {
        let id = id.to_owned();
        let now = now_ms();
        self.write(move |conn| {
            let cur = head(conn, &id)?;
            if let Some(Some(f)) = &place.folder_id {
                let ok: Option<String> = conn
                    .query_row(
                        "SELECT id FROM artifact_folders WHERE id = ?1 AND profile = ?2",
                        params![f, cur.profile],
                        |r| r.get(0),
                    )
                    .optional()?;
                if ok.is_none() {
                    return Err(StoreError::NotFound(format!("artifact folder {f}")));
                }
            }
            if let Some(Some(p)) = &place.project_id {
                let ok: Option<String> = conn
                    .query_row("SELECT id FROM projects WHERE id = ?1", params![p], |r| {
                        r.get(0)
                    })
                    .optional()?;
                if ok.is_none() {
                    return Err(StoreError::NotFound(format!("project {p}")));
                }
            }
            let folder = place.folder_id.unwrap_or(cur.folder_id);
            let project = place.project_id.unwrap_or(cur.project_id);
            // Un déplacement n'est pas une modification du contenu : `updated_at` ne bouge pas.
            let _ = now;
            conn.execute(
                "UPDATE artifacts SET folder_id = ?2, project_id = ?3 WHERE id = ?1",
                params![id, folder, project],
            )?;
            head(conn, &id)
        })
        .await
    }

    /// Les dossiers d'un profil (et de `owner` : ceux sans propriétaire sont à tous), par nom.
    pub async fn artifact_folders(
        &self,
        profile: &str,
        owner: Option<&str>,
    ) -> Result<Vec<ArtifactFolder>> {
        let (profile, owner) = (profile.to_owned(), owner.map(str::to_owned));
        self.read(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "{FOLDER_SELECT} WHERE f.profile = ?1 \
                 AND (?2 IS NULL OR f.owner IS NULL OR LOWER(f.owner) = LOWER(?2)) \
                 ORDER BY LOWER(f.name), f.id"
            ))?;
            let rows = stmt
                .query_map(params![profile, owner], folder_row)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Un dossier par son identifiant.
    pub async fn artifact_folder(&self, id: &str) -> Result<ArtifactFolder> {
        let id = id.to_owned();
        self.read(move |conn| {
            conn.query_row(
                &format!("{FOLDER_SELECT} WHERE f.id = ?1"),
                params![id],
                folder_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("artifact folder {id}")))
        })
        .await
    }

    /// Crée un dossier. Un nom déjà pris (sans tenir compte de la casse) dans le même profil et chez le même
    /// propriétaire est refusé.
    pub async fn artifact_folder_create(
        &self,
        profile: &str,
        owner: Option<&str>,
        name: &str,
    ) -> Result<ArtifactFolder> {
        let name = clean_folder_name(name)?;
        let (profile, owner) = (profile.to_owned(), owner.map(str::to_owned));
        let id = new_folder_id();
        let now = now_ms();
        self.write(move |conn| {
            let n: i64 = conn.query_row(
                "SELECT COUNT(*) FROM artifact_folders WHERE profile = ?1",
                params![profile],
                |r| r.get(0),
            )?;
            if n >= MAX_ARTIFACT_FOLDERS {
                return Err(StoreError::InvalidContent(format!(
                    "at most {MAX_ARTIFACT_FOLDERS} folders"
                )));
            }
            let dup: Option<String> = conn
                .query_row(
                    "SELECT id FROM artifact_folders WHERE profile = ?1 AND LOWER(name) = LOWER(?2) \
                     AND ((owner IS NULL AND ?3 IS NULL) OR LOWER(owner) = LOWER(?3))",
                    params![profile, name, owner],
                    |r| r.get(0),
                )
                .optional()?;
            if dup.is_some() {
                return Err(StoreError::InvalidContent(
                    "a folder with this name already exists".into(),
                ));
            }
            conn.execute(
                "INSERT INTO artifact_folders (id, profile, owner, name, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, profile, owner, name, now],
            )?;
            conn.query_row(
                &format!("{FOLDER_SELECT} WHERE f.id = ?1"),
                params![id],
                folder_row,
            )
            .map_err(Into::into)
        })
        .await
    }

    /// Renomme un dossier.
    pub async fn artifact_folder_rename(&self, id: &str, name: &str) -> Result<ArtifactFolder> {
        let name = clean_folder_name(name)?;
        let id = id.to_owned();
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE artifact_folders SET name = ?2 WHERE id = ?1",
                params![id, name],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("artifact folder {id}")));
            }
            conn.query_row(
                &format!("{FOLDER_SELECT} WHERE f.id = ?1"),
                params![id],
                folder_row,
            )
            .map_err(Into::into)
        })
        .await
    }

    /// Supprime un dossier ; ses artefacts reviennent à la racine. `false` : il n'existait pas.
    pub async fn artifact_folder_delete(&self, id: &str) -> Result<bool> {
        let id = id.to_owned();
        self.write(move |conn| {
            conn.execute(
                "UPDATE artifacts SET folder_id = NULL WHERE folder_id = ?1",
                params![id],
            )?;
            Ok(conn.execute("DELETE FROM artifact_folders WHERE id = ?1", params![id])? > 0)
        })
        .await
    }
}
