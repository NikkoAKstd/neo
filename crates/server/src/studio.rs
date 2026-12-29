//! Studio : les éditeurs embarqués dans la WebUI (installer et servir draw.io).
//!
//! Voir `docs/web/studio.md`. Rien de draw.io n'est dans le dépôt : à la
//! demande d'un administrateur (`neo studio install drawio`, ou le bouton des réglages « Système »), le
//! serveur télécharge la **release officielle de jgraph** (`draw.war`, une archive zip), en vérifie l'empreinte
//! **SHA-256 épinglée** avant tout dépaquetage, l'extrait (chemins jugés, tailles bornées, ni lien ni fichier
//! spécial) dans un dossier temporaire, précompresse les gros fichiers texte en `.gz`, puis le renomme d'un
//! coup en `<dossier de données>/studio/drawio/<version>/`. Le fichier `current` désigne la version servie :
//! un échec ne la touche pas.
//!
//! Le service (`/studio/drawio/…`) est **sans authentification** : la page est chargée dans une iframe
//! `sandbox="allow-scripts"` (origine opaque) qui ne peut pas présenter le jeton ; ce sont des ressources
//! open source, sans donnée d'utilisateur. Chaque réponse porte `Access-Control-Allow-Origin: *` (les scripts
//! d'une origine opaque sont chargés en CORS) ; les pages HTML portent une CSP stricte (aucune requête
//! sortante, aucun cadre hors de ce serveur).

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axum::http::header::{
    HeaderValue, ACCEPT_ENCODING, ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS,
    ACCESS_CONTROL_ALLOW_ORIGIN, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_LENGTH,
    CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, IF_NONE_MATCH, REFERRER_POLICY, VARY,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use neo_tools::daemon::web::fetch::{fetch_bytes_with, Policy, SystemResolver};
use percent_encoding::percent_decode_str;
use serde_json::{json, Value};
use sha2::{Digest, Sha256, Sha512};

/// La version de draw.io que ce serveur installe (release `v29.6.7` de `jgraph/drawio`).
pub const DRAWIO_VERSION: &str = "29.6.7";
/// L'archive officielle.
pub const DRAWIO_URL: &str = "https://github.com/jgraph/drawio/releases/download/v29.6.7/draw.war";
/// Son empreinte SHA-256 (affichée par GitHub à côté de l'asset de la release).
pub const DRAWIO_SHA256: &str = "3612ae00d38866fc99e3a6a8de12cf09fddcb8596dfc00d3e68629c358fe1158";
/// Les seuls hôtes joignables au téléchargement : GitHub et le stockage de ses assets de release.
const DRAWIO_HOSTS: [&str; 3] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// Plafonds de l'installation.
const MAX_ARCHIVE: usize = 96 * 1024 * 1024;
const MAX_TOTAL: u64 = 512 * 1024 * 1024;
const MAX_FILE: u64 = 48 * 1024 * 1024;
const MAX_ENTRIES: usize = 40_000;
/// Plus gros fichier servi.
const MAX_SERVED: u64 = 48 * 1024 * 1024;
/// En dessous, un fichier n'est pas précompressé.
const MIN_GZIP: u64 = 1024;

/// Dossier des éditeurs installés.
pub fn studio_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("studio")
}

/// Les éditeurs du Studio.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Editor {
    /// draw.io (diagrammes), la release officielle de jgraph (une archive zip).
    Drawio,
    /// Mermaid (diagrammes décrits en texte), paquet npm officiel.
    Mermaid,
    /// Excalidraw (tableau blanc), paquets npm officiels (et React qu'il exige).
    Excalidraw,
    /// ffmpeg compilé en WebAssembly (`@ffmpeg/core`), moteur des montages vidéo (sans interface propre).
    Ffmpeg,
}

/// Un fichier d'un paquet npm : l'archive, son empreinte SHA-512 épinglée (hexadécimale, la même que
/// l'`integrity` du registre) et ce qu'on en garde : `(chemin dans l'archive sans `package/`, destination)`.
/// Un chemin qui finit par `/` désigne tout un dossier.
pub struct NpmPackage {
    pub url: &'static str,
    pub sha512: &'static str,
    pub keep: &'static [(&'static str, &'static str)],
}

const NPM_HOSTS: [&str; 1] = ["registry.npmjs.org"];
/// Plafond d'un paquet npm téléchargé.
const MAX_TARBALL: usize = 64 * 1024 * 1024;

const MERMAID_PACKAGES: &[NpmPackage] = &[NpmPackage {
    url: "https://registry.npmjs.org/mermaid/-/mermaid-13.0.0.tgz",
    sha512: "d1493c3c93a94feb308b53e5fadba36b4ae978114da42f0a5cd43016ac81be0831477cb098ce9f0382490d22424e316f3c74a3965cbb76cb9e7631d947818621",
    keep: &[("dist/mermaid.min.js", "mermaid.min.js")],
}];

const EXCALIDRAW_PACKAGES: &[NpmPackage] = &[
    NpmPackage {
        url: "https://registry.npmjs.org/@excalidraw/excalidraw/-/excalidraw-0.17.6.tgz",
        sha512: "7f20a5fb31bf679ca11c387916ad991a6a6172b00b9ae39db484e6f2037877cc389ed9daa294d77137e7000694dd595e0c2e8b8539282ce4c6e8fe6481112222",
        keep: &[
            (
                "dist/excalidraw.production.min.js",
                "excalidraw.production.min.js",
            ),
            ("dist/excalidraw-assets/", "excalidraw-assets/"),
        ],
    },
    NpmPackage {
        url: "https://registry.npmjs.org/react/-/react-18.3.1.tgz",
        sha512: "c12fa1020252851d0a844bcf240adfb8f54dd7e1f3d6dd18ea7e632eb1906e46f8bab80f13fd11bdefb590c075bffa16807826e1621c57e8bb176a53563fb689",
        keep: &[(
            "umd/react.production.min.js",
            "react.production.min.js",
        )],
    },
    NpmPackage {
        url: "https://registry.npmjs.org/react-dom/-/react-dom-18.3.1.tgz",
        sha512: "e66e2740aa7ead945bd3d2cd1f9f463380714e1f76e75ff295b2886e97bb4e91b17c9fbd92fe812e42c15c88e3b296e06e720136a948db7b519d3593d2c9d423",
        keep: &[(
            "umd/react-dom.production.min.js",
            "react-dom.production.min.js",
        )],
    },
];

const FFMPEG_PACKAGES: &[NpmPackage] = &[NpmPackage {
    url: "https://registry.npmjs.org/@ffmpeg/core/-/core-0.12.10.tgz",
    sha512: "7733699679f637195ed9cda2dabac386a701d7dabd7209429169e83130cdf50f65dcfbdd8d959dd477d23e308d59cfe9f10dc24fe12cf5f58e47452101e61064",
    keep: &[
        ("dist/umd/ffmpeg-core.js", "core.js"),
        ("dist/umd/ffmpeg-core.wasm", "core.wasm"),
    ],
}];

/// Les pages d'accueil écrites par Neo autour des bibliothèques npm (voir `assets/studio/`).
const MERMAID_HOST: [(&str, &str); 2] = [
    (
        "index.html",
        include_str!("../assets/studio/mermaid/index.html"),
    ),
    ("host.js", include_str!("../assets/studio/mermaid/host.js")),
];
const EXCALIDRAW_HOST: [(&str, &str); 2] = [
    (
        "index.html",
        include_str!("../assets/studio/excalidraw/index.html"),
    ),
    (
        "host.js",
        include_str!("../assets/studio/excalidraw/host.js"),
    ),
];

const FFMPEG_HOST: [(&str, &str); 2] = [
    (
        "index.html",
        include_str!("../assets/studio/ffmpeg/index.html"),
    ),
    ("host.js", include_str!("../assets/studio/ffmpeg/host.js")),
];

impl Editor {
    pub const ALL: [Editor; 4] = [
        Editor::Drawio,
        Editor::Mermaid,
        Editor::Excalidraw,
        Editor::Ffmpeg,
    ];

    /// Le nom court (chemin `/studio/<nom>/`, dossier de données, argument de la CLI).
    pub fn id(self) -> &'static str {
        match self {
            Editor::Drawio => "drawio",
            Editor::Mermaid => "mermaid",
            Editor::Excalidraw => "excalidraw",
            Editor::Ffmpeg => "ffmpeg",
        }
    }

    pub fn parse(s: &str) -> Option<Editor> {
        Editor::ALL.into_iter().find(|e| e.id() == s)
    }

    /// Le nom affiché.
    pub fn label(self) -> &'static str {
        match self {
            Editor::Drawio => "draw.io",
            Editor::Mermaid => "Mermaid",
            Editor::Excalidraw => "Excalidraw",
            Editor::Ffmpeg => "ffmpeg",
        }
    }

    /// La version que ce serveur installe.
    pub fn wanted(self) -> &'static str {
        match self {
            Editor::Drawio => DRAWIO_VERSION,
            Editor::Mermaid => "13.0.0",
            Editor::Excalidraw => "0.17.6",
            Editor::Ffmpeg => "0.12.10",
        }
    }

    fn packages(self) -> &'static [NpmPackage] {
        match self {
            Editor::Drawio => &[],
            Editor::Mermaid => MERMAID_PACKAGES,
            Editor::Excalidraw => EXCALIDRAW_PACKAGES,
            Editor::Ffmpeg => FFMPEG_PACKAGES,
        }
    }

    fn host_files(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Editor::Drawio => &[],
            Editor::Mermaid => &MERMAID_HOST,
            Editor::Excalidraw => &EXCALIDRAW_HOST,
            Editor::Ffmpeg => &FFMPEG_HOST,
        }
    }

    fn page_csp(self) -> &'static str {
        match self {
            Editor::Drawio => PAGE_CSP,
            Editor::Mermaid => MERMAID_CSP,
            Editor::Excalidraw => EXCALIDRAW_CSP,
            Editor::Ffmpeg => FFMPEG_CSP,
        }
    }

    fn index(self) -> usize {
        Editor::ALL.iter().position(|e| *e == self).unwrap_or(0)
    }
}

pub fn editor_dir(data_dir: &Path, editor: Editor) -> PathBuf {
    studio_dir(data_dir).join(editor.id())
}

fn valid_version(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 32
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
        && !v.starts_with('.')
}

/// La version de draw.io actuellement servie, si elle est installée (dossier présent avec `index.html`).
pub fn drawio_installed(data_dir: &Path) -> Option<String> {
    installed(data_dir, Editor::Drawio)
}

/// La version d'un éditeur actuellement servie, s'il est installé.
pub fn installed(data_dir: &Path, editor: Editor) -> Option<String> {
    let base = editor_dir(data_dir, editor);
    let v = std::fs::read_to_string(base.join("current")).ok()?;
    let v = v.trim();
    (valid_version(v) && base.join(v).join("index.html").is_file()).then(|| v.to_owned())
}

/// Les pages d'accueil sont écrites à l'installation d'un éditeur : sans ceci, une mise à jour du serveur ne les
/// atteindrait jamais. À appeler au démarrage ; un échec est sans gravité (l'ancienne page reste).
pub fn refresh_host_pages(data_dir: &Path) {
    for editor in Editor::ALL {
        let Some(version) = installed(data_dir, editor) else {
            continue;
        };
        let dir = editor_dir(data_dir, editor).join(version);
        for (name, text) in editor.host_files() {
            let file = dir.join(name);
            if std::fs::read_to_string(&file).is_ok_and(|t| t == *text) {
                continue;
            }
            // La copie compressée d'abord : elle serait servie à la place.
            for ext in ["gz", "br"] {
                let _ = std::fs::remove_file(dir.join(format!("{name}.{ext}")));
            }
            if let Err(e) = std::fs::write(&file, text) {
                eprintln!(
                    "neo-server: studio page {} not refreshed: {e}",
                    file.display()
                );
            }
        }
    }
}

// ------------------------------------------------------------------------------- l'état de l'installation

#[derive(Clone)]
enum State {
    Idle,
    Installing,
    Failed(String),
}

/// Un état par éditeur (dans l'ordre de [`Editor::ALL`]) : on peut en installer deux à la fois.
static STATES: [Mutex<State>; 4] = [
    Mutex::new(State::Idle),
    Mutex::new(State::Idle),
    Mutex::new(State::Idle),
    Mutex::new(State::Idle),
];

/// Ce que `GET /api/studio` et `neo studio status` montrent.
pub fn status(data_dir: &Path) -> Value {
    let mut all = serde_json::Map::new();
    for ed in Editor::ALL {
        let (state, error) = match &*STATES[ed.index()].lock().unwrap() {
            State::Idle => ("idle", None),
            State::Installing => ("installing", None),
            State::Failed(m) => ("failed", Some(m.clone())),
        };
        all.insert(
            ed.id().to_owned(),
            json!({
                "wanted": ed.wanted(),
                "installed": installed(data_dir, ed),
                "state": state,
                "error": error,
            }),
        );
    }
    Value::Object(all)
}

/// Où prendre l'archive.
pub enum Source {
    /// La release officielle (réseau : `github.com` et le stockage de ses assets seulement).
    Download,
    /// Un fichier local (réseau fermé) : la même empreinte est exigée. Pour draw.io, le `draw.war` ; pour
    /// Mermaid et Excalidraw, un dossier qui contient les archives `.tgz` de npm (même nom qu'au registre).
    File(PathBuf),
}

/// Installe draw.io ; rend la version installée.
pub async fn install_drawio(data_dir: &Path, source: Source) -> Result<String, String> {
    install(data_dir, Editor::Drawio, source).await
}

/// Installe un éditeur ; rend la version installée. Une seule installation à la fois par éditeur.
pub async fn install(data_dir: &Path, editor: Editor, source: Source) -> Result<String, String> {
    {
        let mut st = STATES[editor.index()].lock().unwrap();
        if matches!(*st, State::Installing) {
            return Err("an installation is already running".into());
        }
        *st = State::Installing;
    }
    let result = match editor {
        Editor::Drawio => install_inner(data_dir, source).await,
        _ => install_npm(data_dir, editor, source).await,
    };
    *STATES[editor.index()].lock().unwrap() = match &result {
        Ok(_) => State::Idle,
        Err(m) => State::Failed(m.clone()),
    };
    result
}

/// Télécharge (ou lit) les paquets npm d'un éditeur et les met en service.
async fn install_npm(data_dir: &Path, editor: Editor, source: Source) -> Result<String, String> {
    let mut blobs: Vec<Vec<u8>> = Vec::new();
    for pkg in editor.packages() {
        let bytes = match &source {
            Source::Download => {
                let policy =
                    Policy::strict_for_hosts(NPM_HOSTS.iter().map(|h| (*h).to_owned()).collect());
                fetch_bytes_with(pkg.url, 600, MAX_TARBALL, &policy, &SystemResolver)
                    .await
                    .map_err(|e| format!("the download of {} failed ({e})", editor.label()))?
                    .bytes
            }
            Source::File(dir) => {
                let name = pkg.url.rsplit('/').next().unwrap_or_default();
                let p = dir.join(name);
                let meta = tokio::fs::metadata(&p)
                    .await
                    .map_err(|_| format!("{name} is not in {}", dir.display()))?;
                if !meta.is_file() || meta.len() > MAX_TARBALL as u64 {
                    return Err(format!("{name} is not a regular file, or too large"));
                }
                tokio::fs::read(&p)
                    .await
                    .map_err(|_| format!("{name} cannot be read"))?
            }
        };
        blobs.push(bytes);
    }
    let dir = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || install_npm_blobs(&dir, editor, &blobs))
        .await
        .map_err(|_| "the installation was interrupted".to_owned())?
}

/// Vérifie les archives npm (SHA-512), en extrait ce qu'on garde, ajoute les pages d'accueil, précompresse
/// et met en service. Bloquant.
pub fn install_npm_blobs(
    data_dir: &Path,
    editor: Editor,
    blobs: &[Vec<u8>],
) -> Result<String, String> {
    install_packages(data_dir, editor, editor.packages(), blobs)
}

fn install_packages(
    data_dir: &Path,
    editor: Editor,
    packages: &[NpmPackage],
    blobs: &[Vec<u8>],
) -> Result<String, String> {
    if packages.len() != blobs.len() {
        return Err("a package is missing".into());
    }
    for (pkg, b) in packages.iter().zip(blobs) {
        if hex(&Sha512::digest(b)) != pkg.sha512 {
            return Err(
                "the SHA-512 of a package is not the expected one: nothing was installed".into(),
            );
        }
    }
    put_in_service(data_dir, editor, editor.wanted(), |tmp| {
        std::fs::create_dir_all(tmp).map_err(|e| format!("cannot create a folder: {e}"))?;
        for (pkg, b) in packages.iter().zip(blobs) {
            extract_npm(b, pkg, tmp)?;
        }
        for (name, text) in editor.host_files() {
            std::fs::write(tmp.join(name), text)
                .map_err(|e| format!("cannot write {name}: {e}"))?;
        }
        precompress(tmp)
    })
}

/// Extrait d'une archive npm (`.tgz`, tout sous `package/`) les fichiers de `pkg.keep`.
fn extract_npm(bytes: &[u8], pkg: &NpmPackage, dest: &Path) -> Result<(), String> {
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
    let entries = ar
        .entries()
        .map_err(|_| "a package is not a valid archive".to_owned())?;
    let mut total: u64 = 0;
    let mut count = 0usize;
    let mut found = vec![false; pkg.keep.len()];
    for entry in entries {
        let mut entry = entry.map_err(|_| "a package is damaged".to_owned())?;
        count += 1;
        if count > MAX_ENTRIES {
            return Err("a package holds too many entries".into());
        }
        if !entry.header().entry_type().is_file() {
            // Dossiers ignorés ; liens et fichiers spéciaux refusés.
            if entry.header().entry_type().is_dir() {
                continue;
            }
            return Err("a package holds a link or a special file".into());
        }
        let name = entry
            .path()
            .map_err(|_| "a package holds an invalid name".to_owned())?
            .to_string_lossy()
            .into_owned();
        let parts = safe_parts(&name).ok_or_else(|| format!("unsafe path in a package: {name}"))?;
        let rel = parts.get(1..).unwrap_or_default().join("/");
        let Some((i, dest_rel)) = pkg.keep.iter().enumerate().find_map(|(i, (src, dst))| {
            if let Some(dir) = src.strip_suffix('/') {
                rel.strip_prefix(dir)
                    .and_then(|r| r.strip_prefix('/'))
                    .map(|r| (i, format!("{dst}{r}")))
            } else {
                (rel == *src).then(|| (i, (*dst).to_owned()))
            }
        }) else {
            continue;
        };
        let dest_parts =
            safe_parts(&dest_rel).ok_or_else(|| format!("unsafe path in a package: {name}"))?;
        if dest_parts.is_empty() || dest_parts.iter().any(|p| p.starts_with('.')) {
            continue;
        }
        if entry.size() > MAX_FILE {
            return Err(format!("a file of a package is too large: {name}"));
        }
        total += entry.size();
        if total > MAX_TOTAL {
            return Err("a package is too large once extracted".into());
        }
        let mut target = dest.to_path_buf();
        target.extend(&dest_parts);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("cannot create a folder: {e}"))?;
        }
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map_err(|e| format!("cannot write {name}: {e}"))?;
        std::io::copy(&mut entry.by_ref().take(MAX_FILE + 1), &mut out)
            .map_err(|e| format!("cannot write {name}: {e}"))?;
        found[i] = true;
    }
    if let Some(i) = found.iter().position(|f| !f) {
        return Err(format!("a package lacks {}", pkg.keep[i].0));
    }
    Ok(())
}

async fn install_inner(data_dir: &Path, source: Source) -> Result<String, String> {
    let bytes = match source {
        Source::Download => {
            let policy =
                Policy::strict_for_hosts(DRAWIO_HOSTS.iter().map(|h| (*h).to_owned()).collect());
            fetch_bytes_with(DRAWIO_URL, 900, MAX_ARCHIVE, &policy, &SystemResolver)
                .await
                .map_err(|e| format!("the download of draw.io failed ({e})"))?
                .bytes
        }
        Source::File(p) => {
            let meta = tokio::fs::metadata(&p)
                .await
                .map_err(|_| "the archive cannot be read".to_owned())?;
            if !meta.is_file() || meta.len() > MAX_ARCHIVE as u64 {
                return Err("the archive is not a regular file, or too large".into());
            }
            tokio::fs::read(&p)
                .await
                .map_err(|_| "the archive cannot be read".to_owned())?
        }
    };
    let dir = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        install_from_bytes(&dir, &bytes, DRAWIO_SHA256, DRAWIO_VERSION)
    })
    .await
    .map_err(|_| "the installation was interrupted".to_owned())?
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Les segments d'un nom d'entrée, s'il reste sous la racine ; `None` : à refuser.
fn safe_parts(name: &str) -> Option<Vec<&str>> {
    if name.contains(['\\', '\0']) || name.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for seg in name.split('/') {
        match seg {
            "" => continue,
            "." | ".." => return None,
            s if s.len() > 255 || s.contains(':') => return None,
            s => parts.push(s),
        }
    }
    Some(parts)
}

/// Vérifie `bytes` (empreinte), l'extrait, le précompresse et le met en service. Bloquant.
pub fn install_from_bytes(
    data_dir: &Path,
    bytes: &[u8],
    expected_sha256: &str,
    version: &str,
) -> Result<String, String> {
    if !valid_version(version) {
        return Err("invalid version".into());
    }
    if hex(&Sha256::digest(bytes)) != expected_sha256.to_ascii_lowercase() {
        return Err(
            "the SHA-256 of the archive is not the expected one: nothing was installed".into(),
        );
    }
    put_in_service(data_dir, Editor::Drawio, version, |tmp| {
        extract(bytes, tmp).and_then(|()| precompress(tmp))
    })
}

/// Construit la version dans un dossier temporaire (`build`), puis la met en service d'un coup : un échec
/// ne touche pas la version servie.
fn put_in_service(
    data_dir: &Path,
    editor: Editor,
    version: &str,
    build: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<String, String> {
    if !valid_version(version) {
        return Err("invalid version".into());
    }
    let label = editor.label();
    let base = editor_dir(data_dir, editor);
    std::fs::create_dir_all(&base).map_err(|e| format!("cannot create {}: {e}", base.display()))?;
    let tmp = base.join(format!(
        ".tmp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    if let Err(e) = build(&tmp) {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    let live = base.join(version);
    let old = base.join(format!(".old-{}", std::process::id()));
    let had = live.exists();
    let swap = (|| -> std::io::Result<()> {
        if had {
            std::fs::rename(&live, &old)?;
        }
        std::fs::rename(&tmp, &live)?;
        let cur_tmp = base.join(".current.tmp");
        std::fs::write(&cur_tmp, version)?;
        std::fs::rename(&cur_tmp, base.join("current"))
    })();
    if let Err(e) = swap {
        let _ = std::fs::remove_dir_all(&tmp);
        if had && !live.exists() {
            let _ = std::fs::rename(&old, &live);
        }
        return Err(format!("cannot put {label} in place: {e}"));
    }
    let _ = std::fs::remove_dir_all(&old);
    // Les versions plus anciennes ne servent plus.
    if let Ok(rd) = std::fs::read_dir(&base) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n != version && n != "current" && valid_version(&n) && e.path().is_dir() {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    Ok(version.to_owned())
}

/// Extrait l'archive dans `dest` (qui ne doit pas exister) : tout nom douteux fait échouer l'ensemble.
fn extract(bytes: &[u8], dest: &Path) -> Result<(), String> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| "the archive is not a valid zip file".to_owned())?;
    if z.len() > MAX_ENTRIES {
        return Err(format!("the archive holds more than {MAX_ENTRIES} entries"));
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("cannot create a folder: {e}"))?;
    let mut total: u64 = 0;
    for i in 0..z.len() {
        let mut f = z
            .by_index(i)
            .map_err(|_| "the archive is damaged".to_owned())?;
        let name = f.name().map(|n| n.to_string()).unwrap_or_default();
        let parts =
            safe_parts(&name).ok_or_else(|| format!("unsafe path in the archive: {name}"))?;
        if f.is_symlink() {
            return Err(format!("the archive holds a link: {name}"));
        }
        // La partie Java de la release n'a rien à faire ici ; les fichiers cachés non plus.
        if parts.is_empty()
            || matches!(parts[0], "WEB-INF" | "META-INF")
            || parts.iter().any(|p| p.starts_with('.'))
        {
            continue;
        }
        let mut target = dest.to_path_buf();
        target.extend(&parts);
        if f.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| format!("cannot create a folder: {e}"))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("cannot create a folder: {e}"))?;
        }
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map_err(|e| format!("cannot write {name}: {e}"))?;
        let mut left = MAX_FILE + 1;
        let mut buf = [0u8; 64 * 1024];
        let mut size: u64 = 0;
        loop {
            let want = buf.len().min(left as usize);
            let n = f
                .read(&mut buf[..want])
                .map_err(|_| format!("the archive is damaged ({name})"))?;
            if n == 0 {
                break;
            }
            left -= n as u64;
            size += n as u64;
            if size > MAX_FILE {
                return Err(format!("a file of the archive is too large: {name}"));
            }
            total += n as u64;
            if total > MAX_TOTAL {
                return Err("the archive is too large once extracted".into());
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("cannot write {name}: {e}"))?;
        }
    }
    if !dest.join("index.html").is_file() {
        return Err("the archive is not draw.io (no index.html)".into());
    }
    Ok(())
}

/// Les fichiers qu'il vaut la peine de compresser.
fn compressible(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).unwrap_or(""),
        "js" | "mjs" | "css" | "html" | "json" | "svg" | "xml" | "txt" | "map" | "wasm"
    )
}

/// Écrit `<fichier>.gz` à côté des gros fichiers texte (servi quand le navigateur accepte gzip).
fn precompress(dir: &Path) -> Result<(), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    for e in rd.flatten() {
        let path = e.path();
        let Ok(ty) = e.file_type() else { continue };
        if ty.is_dir() {
            precompress(&path)?;
        } else if ty.is_file() && compressible(&path) {
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            if len < MIN_GZIP {
                continue;
            }
            let data = std::fs::read(&path).map_err(|e| format!("cannot read a file: {e}"))?;
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
            enc.write_all(&data)
                .map_err(|e| format!("cannot compress a file: {e}"))?;
            let gz = enc
                .finish()
                .map_err(|e| format!("cannot compress a file: {e}"))?;
            if (gz.len() as u64) * 10 < len * 9 {
                let mut name = path.clone().into_os_string();
                name.push(".gz");
                std::fs::write(&name, gz).map_err(|e| format!("cannot write a file: {e}"))?;
            }
        }
    }
    Ok(())
}

// ----------------------------------------------------------------------------------------------- le service

/// Le chemin appartient-il au Studio ?
pub fn is_studio_path(path: &str) -> bool {
    path == "/studio" || path.starts_with("/studio/")
}

/// Pages de draw.io : aucune requête hors de ce serveur, aucun cadre qui ne soit pas de ce serveur.
const PAGE_CSP: &str = "default-src 'none'; script-src 'self' 'unsafe-inline' blob:; \
    style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; \
    connect-src 'self' data: blob:; worker-src 'self' blob:; frame-src 'self' blob: data:; \
    object-src 'none'; base-uri 'self'; form-action 'none'; frame-ancestors 'self'";

/// Mermaid : aucun script en ligne, aucune requête sortante (le rendu reste dans le cadre).
const MERMAID_CSP: &str =
    "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
    img-src 'self' data: blob:; font-src 'self' data:; connect-src 'none'; frame-ancestors 'self'; \
    base-uri 'none'; form-action 'none'";

/// Excalidraw : ses polices et ses traductions sont lues sur ce serveur ; rien ne sort.
const EXCALIDRAW_CSP: &str = "default-src 'none'; script-src 'self' 'unsafe-inline' blob:; \
    style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; \
    connect-src 'self' data: blob:; worker-src 'self' blob:; frame-ancestors 'self'; \
    base-uri 'none'; form-action 'none'";

/// ffmpeg : le moteur tourne dans un fil créé depuis un blob et compile du WebAssembly ; il ne lit que ce
/// serveur (le cœur `core.js`/`core.wasm`), rien ne sort.
const FFMPEG_CSP: &str = "default-src 'none'; script-src 'self' blob: 'wasm-unsafe-eval'; \
    connect-src 'self' blob:; worker-src blob:; frame-ancestors 'self'; \
    base-uri 'none'; form-action 'none'";

/// L'éditeur d'un chemin `/studio/<éditeur>[/…]`.
fn editor_of(path: &str) -> Option<Editor> {
    let rest = path.strip_prefix("/studio/")?;
    Editor::parse(rest.split('/').next()?)
}

fn content_type(file: &Path) -> &'static str {
    match file.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "xml" => "application/xml",
        "txt" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "gif" => "image/gif",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn cors(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    h.insert(
        ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, HEAD, OPTIONS"),
    );
    h.insert(ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("*"));
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    r
}

fn not_found() -> Response {
    cors(StatusCode::NOT_FOUND.into_response())
}

/// Le fichier d'une requête, sous la racine de la version servie (jamais en dehors, liens compris).
async fn resolve(data_dir: &Path, editor: Editor, request_path: &str) -> Option<(PathBuf, String)> {
    let version = installed(data_dir, editor)?;
    let rest = request_path
        .strip_prefix("/studio/")?
        .strip_prefix(editor.id())?;
    let decoded = percent_decode_str(rest).decode_utf8().ok()?;
    if decoded.contains(['\\', '\0']) {
        return None;
    }
    let mut rel = PathBuf::new();
    for seg in decoded.split('/').filter(|s| !s.is_empty()) {
        if seg.starts_with('.') {
            return None;
        }
        rel.push(seg);
    }
    let root = tokio::fs::canonicalize(editor_dir(data_dir, editor).join(&version))
        .await
        .ok()?;
    let base = root.join(&rel);
    let mut candidates = vec![base.clone()];
    candidates.push(base.join("index.html"));
    for cand in candidates {
        let Ok(real) = tokio::fs::canonicalize(&cand).await else {
            continue;
        };
        if !real.starts_with(&root) {
            return None;
        }
        if tokio::fs::metadata(&real).await.is_ok_and(|m| m.is_file()) {
            return Some((real, version));
        }
    }
    None
}

/// `GET /studio/drawio/…` : un fichier de la version installée de draw.io.
pub async fn serve(data_dir: PathBuf, method: Method, uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path();
    let Some(editor) = editor_of(path) else {
        return not_found();
    };
    if method == Method::OPTIONS {
        return cors(StatusCode::NO_CONTENT.into_response());
    }
    if method != Method::GET && method != Method::HEAD {
        return cors(StatusCode::METHOD_NOT_ALLOWED.into_response());
    }
    let Some((file, version)) = resolve(&data_dir, editor, path).await else {
        return not_found();
    };
    let Ok(meta) = tokio::fs::metadata(&file).await else {
        return not_found();
    };
    if meta.len() > MAX_SERVED {
        return not_found();
    }
    let ctype = content_type(&file);
    let accepts_gzip = headers
        .get(ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim().starts_with("gzip")));
    let mut gz_name = file.clone().into_os_string();
    gz_name.push(".gz");
    let gz = PathBuf::from(gz_name);
    let (send, gzipped) =
        if accepts_gzip && tokio::fs::metadata(&gz).await.is_ok_and(|m| m.is_file()) {
            (gz, true)
        } else {
            (file.clone(), false)
        };
    let etag = format!(
        "\"{version}-{}-{}{}\"",
        meta.len(),
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0),
        if gzipped { "-gz" } else { "" }
    );
    let fresh = headers
        .get(IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag));
    let mut resp = if fresh {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let Ok(bytes) = tokio::fs::read(&send).await else {
            return not_found();
        };
        if method == Method::HEAD {
            let mut r = StatusCode::OK.into_response();
            if let Ok(len) = HeaderValue::from_str(&bytes.len().to_string()) {
                r.headers_mut().insert(CONTENT_LENGTH, len);
            }
            r
        } else {
            (StatusCode::OK, bytes).into_response()
        }
    };
    let h = resp.headers_mut();
    if !fresh {
        h.insert(CONTENT_TYPE, HeaderValue::from_static(ctype));
        if gzipped {
            h.insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        }
    }
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(ETAG, v);
    }
    h.insert(VARY, HeaderValue::from_static("Accept-Encoding"));
    h.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=3600"),
    );
    if ctype.starts_with("text/html") {
        h.insert(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(editor.page_csp()),
        );
    }
    cors(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une archive de test : `(nom, contenu)` ; un nom qui finit par `/` est un dossier.
    fn war(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            if name.ends_with('/') {
                w.add_directory(*name, opts).unwrap();
            } else {
                w.start_file(*name, opts).unwrap();
                w.write_all(data).unwrap();
            }
        }
        w.finish().unwrap().into_inner()
    }

    fn sha(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    fn big_js() -> Vec<u8> {
        "var a = 1; // neo\n".repeat(2000).into_bytes()
    }

    fn sample() -> Vec<u8> {
        let js = big_js();
        war(&[
            ("index.html", b"<html>draw</html>"),
            ("js/", b""),
            ("js/app.min.js", &js),
            ("WEB-INF/web.xml", b"<web/>"),
            ("META-INF/MANIFEST.MF", b"x"),
            (".hidden", b"no"),
        ])
    }

    /// Une archive npm de test : tout sous `package/`.
    fn tgz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (name, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, format!("package/{name}"), *data)
                .unwrap();
        }
        let raw = b.into_inner().unwrap();
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(&raw).unwrap();
        enc.finish().unwrap()
    }

    fn pkg(blob: &[u8], keep: &'static [(&'static str, &'static str)]) -> NpmPackage {
        NpmPackage {
            url: "https://registry.npmjs.org/x/-/x-1.0.0.tgz",
            sha512: Box::leak(hex(&Sha512::digest(blob)).into_boxed_str()),
            keep,
        }
    }

    #[test]
    fn the_npm_pins_look_like_sha512_and_every_editor_has_a_page() {
        for ed in [Editor::Mermaid, Editor::Excalidraw, Editor::Ffmpeg] {
            assert!(!ed.packages().is_empty());
            for p in ed.packages() {
                assert_eq!(p.sha512.len(), 128, "{}", p.url);
                assert!(p.sha512.bytes().all(|b| b.is_ascii_hexdigit()));
                assert!(p.url.starts_with("https://registry.npmjs.org/"));
            }
            assert!(ed.host_files().iter().any(|(n, _)| *n == "index.html"));
            assert!(ed.page_csp().contains("frame-ancestors 'self'"));
        }
        assert_eq!(
            editor_of("/studio/mermaid/index.html"),
            Some(Editor::Mermaid)
        );
        assert_eq!(editor_of("/studio/nothing/x"), None);
        assert_eq!(editor_of("/studio"), None);
    }

    #[test]
    fn the_host_pages_of_an_installed_editor_follow_the_server() {
        let d = tempfile::tempdir().unwrap();
        let blob = tgz(&[("dist/lib.min.js", b"x")]);
        let p = pkg(&blob, &[("dist/lib.min.js", "lib.js")]);
        let v = install_packages(
            d.path(),
            Editor::Excalidraw,
            std::slice::from_ref(&p),
            std::slice::from_ref(&blob),
        )
        .unwrap();
        // What an older server left there, with its compressed copy.
        let live = editor_dir(d.path(), Editor::Excalidraw).join(&v);
        std::fs::write(live.join("host.js"), "old").unwrap();
        std::fs::write(live.join("host.js.gz"), "old").unwrap();
        refresh_host_pages(d.path());
        assert_eq!(
            std::fs::read_to_string(live.join("host.js")).unwrap(),
            include_str!("../assets/studio/excalidraw/host.js")
        );
        assert!(!live.join("host.js.gz").exists());
        // An editor that is not installed gets nothing.
        assert!(!editor_dir(d.path(), Editor::Mermaid).exists());
    }

    #[test]
    fn npm_packages_are_verified_filtered_and_put_in_service() {
        let d = tempfile::tempdir().unwrap();
        let big = "var a = 1;\n".repeat(500).into_bytes();
        let blob = tgz(&[
            ("dist/lib.min.js", &big),
            ("dist/assets/a.txt", b"hello"),
            ("dist/assets/sub/b.txt", b"world"),
            ("dist/other.js", b"no"),
            ("README.md", b"no"),
        ]);
        let p = pkg(
            &blob,
            &[("dist/lib.min.js", "lib.js"), ("dist/assets/", "assets/")],
        );
        let blobs = vec![blob.clone()];
        let v =
            install_packages(d.path(), Editor::Mermaid, std::slice::from_ref(&p), &blobs).unwrap();
        assert_eq!(v, Editor::Mermaid.wanted());
        let live = editor_dir(d.path(), Editor::Mermaid).join(&v);
        assert!(live.join("lib.js").is_file());
        assert!(live.join("lib.js.gz").is_file());
        assert!(live.join("assets/a.txt").is_file());
        assert!(live.join("assets/sub/b.txt").is_file());
        assert!(!live.join("other.js").exists());
        assert!(!live.join("README.md").exists());
        // Les pages d'accueil de Neo sont ajoutées.
        assert!(live.join("index.html").is_file());
        assert!(live.join("host.js").is_file());
        assert_eq!(
            installed(d.path(), Editor::Mermaid).as_deref(),
            Some(v.as_str())
        );
        assert!(installed(d.path(), Editor::Excalidraw).is_none());
    }

    #[test]
    fn a_wrong_npm_digest_or_a_missing_file_installs_nothing() {
        let d = tempfile::tempdir().unwrap();
        let blob = tgz(&[("dist/lib.min.js", b"x")]);
        let mut p = pkg(&blob, &[("dist/lib.min.js", "lib.js")]);
        p.sha512 = Box::leak("0".repeat(128).into_boxed_str());
        let e = install_packages(d.path(), Editor::Mermaid, &[p], std::slice::from_ref(&blob))
            .unwrap_err();
        assert!(e.contains("SHA-512"), "{e}");
        let p = pkg(&blob, &[("dist/absent.js", "lib.js")]);
        let e = install_packages(d.path(), Editor::Mermaid, &[p], &[blob]).unwrap_err();
        assert!(e.contains("lacks"), "{e}");
        assert!(installed(d.path(), Editor::Mermaid).is_none());
    }

    #[test]
    fn an_npm_package_with_an_unsafe_path_or_a_link_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let mut b = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        h.set_link_name("/etc/passwd").unwrap();
        h.set_cksum();
        b.append_data(&mut h, "package/dist/lib.min.js", &b""[..])
            .unwrap();
        let raw = b.into_inner().unwrap();
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(&raw).unwrap();
        let blob = enc.finish().unwrap();
        let p = pkg(&blob, &[("dist/lib.min.js", "lib.js")]);
        let e = install_packages(d.path(), Editor::Mermaid, &[p], &[blob]).unwrap_err();
        assert!(e.contains("link"), "{e}");
        assert!(installed(d.path(), Editor::Mermaid).is_none());
    }

    #[test]
    fn the_pinned_digest_looks_like_a_sha256() {
        assert_eq!(DRAWIO_SHA256.len(), 64);
        assert!(DRAWIO_SHA256.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(DRAWIO_URL.contains(&format!("v{DRAWIO_VERSION}")));
    }

    #[test]
    fn a_wrong_digest_installs_nothing() {
        let d = tempfile::tempdir().unwrap();
        let z = sample();
        let e = install_from_bytes(d.path(), &z, &"0".repeat(64), "1.0.0").unwrap_err();
        assert!(e.contains("SHA-256"), "{e}");
        assert!(drawio_installed(d.path()).is_none());
        assert!(!editor_dir(d.path(), Editor::Drawio).join("1.0.0").exists());
    }

    #[test]
    fn an_archive_is_extracted_compressed_and_put_in_service() {
        let d = tempfile::tempdir().unwrap();
        let z = sample();
        let v = install_from_bytes(d.path(), &z, &sha(&z), "1.0.0").unwrap();
        assert_eq!(v, "1.0.0");
        assert_eq!(drawio_installed(d.path()).as_deref(), Some("1.0.0"));
        let live = editor_dir(d.path(), Editor::Drawio).join("1.0.0");
        assert!(live.join("index.html").is_file());
        assert!(live.join("js/app.min.js").is_file());
        assert!(live.join("js/app.min.js.gz").is_file());
        // La petite page n'est pas précompressée ; la partie Java et les fichiers cachés sont ignorés.
        assert!(!live.join("index.html.gz").exists());
        assert!(!live.join("WEB-INF").exists());
        assert!(!live.join("META-INF").exists());
        assert!(!live.join(".hidden").exists());
        // Aucun dossier temporaire ne reste.
        let left: Vec<_> = std::fs::read_dir(editor_dir(d.path(), Editor::Drawio))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            left.iter().all(|n| n == "1.0.0" || n == "current"),
            "{left:?}"
        );
    }

    #[test]
    fn a_new_version_replaces_the_old_one() {
        let d = tempfile::tempdir().unwrap();
        let z = sample();
        install_from_bytes(d.path(), &z, &sha(&z), "1.0.0").unwrap();
        install_from_bytes(d.path(), &z, &sha(&z), "1.0.1").unwrap();
        assert_eq!(drawio_installed(d.path()).as_deref(), Some("1.0.1"));
        assert!(!editor_dir(d.path(), Editor::Drawio).join("1.0.0").exists());
        // Réinstaller la même version marche aussi.
        install_from_bytes(d.path(), &z, &sha(&z), "1.0.1").unwrap();
        assert_eq!(drawio_installed(d.path()).as_deref(), Some("1.0.1"));
    }

    #[test]
    fn a_failure_keeps_the_installed_version() {
        let d = tempfile::tempdir().unwrap();
        let z = sample();
        install_from_bytes(d.path(), &z, &sha(&z), "1.0.0").unwrap();
        let bad = war(&[("readme.txt", b"no index")]);
        let e = install_from_bytes(d.path(), &bad, &sha(&bad), "1.0.1").unwrap_err();
        assert!(e.contains("index.html"), "{e}");
        assert_eq!(drawio_installed(d.path()).as_deref(), Some("1.0.0"));
        assert!(!editor_dir(d.path(), Editor::Drawio).join("1.0.1").exists());
        let tmp = std::fs::read_dir(editor_dir(d.path(), Editor::Drawio))
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(".tmp"));
        assert!(!tmp, "a temporary folder was left behind");
    }

    #[test]
    fn unsafe_entries_are_refused() {
        for name in [
            "../evil.js",
            "a/../../evil.js",
            "/abs.js",
            "a\\b.js",
            "c:/x.js",
        ] {
            let d = tempfile::tempdir().unwrap();
            let z = war(&[("index.html", b"x"), (name, b"evil")]);
            let e = install_from_bytes(d.path(), &z, &sha(&z), "1.0.0").unwrap_err();
            assert!(e.contains("unsafe path"), "{name}: {e}");
            assert!(drawio_installed(d.path()).is_none());
            assert!(!d.path().join("evil.js").exists());
        }
    }

    #[test]
    fn a_link_in_the_archive_is_refused() {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        w.start_file("index.html", opts).unwrap();
        w.write_all(b"x").unwrap();
        w.add_symlink("link", "/etc/passwd", opts).unwrap();
        let z = w.finish().unwrap().into_inner();
        let d = tempfile::tempdir().unwrap();
        let e = install_from_bytes(d.path(), &z, &sha(&z), "1.0.0").unwrap_err();
        assert!(e.contains("link"), "{e}");
    }

    #[test]
    fn something_that_is_not_a_zip_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let junk = b"not a zip".to_vec();
        let e = install_from_bytes(d.path(), &junk, &sha(&junk), "1.0.0").unwrap_err();
        assert!(e.contains("zip"), "{e}");
    }

    async fn get(d: &Path, path: &str, accept_gzip: bool, inm: Option<&str>) -> Response {
        let mut h = HeaderMap::new();
        if accept_gzip {
            h.insert(ACCEPT_ENCODING, HeaderValue::from_static("gzip, br"));
        }
        if let Some(t) = inm {
            h.insert(IF_NONE_MATCH, HeaderValue::from_str(t).unwrap());
        }
        serve(d.to_path_buf(), Method::GET, path.parse().unwrap(), h).await
    }

    async fn body(r: Response) -> Vec<u8> {
        use http_body_util::BodyExt;
        r.into_body().collect().await.unwrap().to_bytes().to_vec()
    }

    #[tokio::test]
    async fn the_installed_files_are_served_with_the_right_headers() {
        let d = tempfile::tempdir().unwrap();
        let z = sample();
        install_from_bytes(d.path(), &z, &sha(&z), "1.0.0").unwrap();

        let page = get(d.path(), "/studio/drawio/index.html", false, None).await;
        assert_eq!(page.status(), StatusCode::OK);
        assert_eq!(page.headers()[ACCESS_CONTROL_ALLOW_ORIGIN], "*");
        assert!(page.headers().get("x-frame-options").is_none());
        let csp = page.headers()[CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .to_owned();
        assert!(csp.contains("frame-ancestors 'self'") && !csp.contains("unsafe-eval"));
        assert_eq!(body(page).await, b"<html>draw</html>");
        // `/studio/drawio/` et `/studio/drawio` servent la page d'accueil.
        for p in ["/studio/drawio/", "/studio/drawio"] {
            assert_eq!(
                get(d.path(), p, false, None).await.status(),
                StatusCode::OK,
                "{p}"
            );
        }

        // Le script n'est pas une page : pas de CSP ; gzip seulement si le navigateur l'accepte.
        let plain = get(d.path(), "/studio/drawio/js/app.min.js", false, None).await;
        assert!(plain.headers().get(CONTENT_ENCODING).is_none());
        assert!(plain.headers().get(CONTENT_SECURITY_POLICY).is_none());
        assert_eq!(body(plain).await, big_js());
        let zipped = get(d.path(), "/studio/drawio/js/app.min.js", true, None).await;
        assert_eq!(zipped.headers()[CONTENT_ENCODING], "gzip");
        assert_eq!(zipped.headers()[VARY], "Accept-Encoding");
        let etag = zipped.headers()[ETAG].to_str().unwrap().to_owned();
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(&body(zipped).await[..])
            .read_to_end(&mut raw)
            .unwrap();
        assert_eq!(raw, big_js());
        // Revalidation.
        let again = get(d.path(), "/studio/drawio/js/app.min.js", true, Some(&etag)).await;
        assert_eq!(again.status(), StatusCode::NOT_MODIFIED);
    }

    #[tokio::test]
    async fn nothing_is_served_outside_the_installed_folder() {
        let d = tempfile::tempdir().unwrap();
        // Pas installé.
        assert_eq!(
            get(d.path(), "/studio/drawio/index.html", false, None)
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        let z = sample();
        install_from_bytes(d.path(), &z, &sha(&z), "1.0.0").unwrap();
        std::fs::write(d.path().join("secret.txt"), "secret").unwrap();
        for p in [
            "/studio/drawio/../../secret.txt",
            "/studio/drawio/%2e%2e/%2e%2e/secret.txt",
            "/studio/drawio/..%2f..%2fsecret.txt",
            "/studio/drawio/.tmp",
            "/studio/drawio/current",
            "/studio/drawio/nope.js",
            "/studio/other/index.html",
        ] {
            let r = get(d.path(), p, false, None).await;
            assert_eq!(r.status(), StatusCode::NOT_FOUND, "{p}");
            assert_eq!(r.headers()[ACCESS_CONTROL_ALLOW_ORIGIN], "*");
        }
        let post = serve(
            d.path().to_path_buf(),
            Method::POST,
            "/studio/drawio/index.html".parse().unwrap(),
            HeaderMap::new(),
        )
        .await;
        assert_eq!(post.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_link_out_of_the_folder_is_not_followed() {
        let d = tempfile::tempdir().unwrap();
        let z = sample();
        install_from_bytes(d.path(), &z, &sha(&z), "1.0.0").unwrap();
        std::fs::write(d.path().join("secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(
            d.path().join("secret.txt"),
            editor_dir(d.path(), Editor::Drawio).join("1.0.0/leak.txt"),
        )
        .unwrap();
        assert_eq!(
            get(d.path(), "/studio/drawio/leak.txt", false, None)
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn the_status_says_what_is_installed() {
        let d = tempfile::tempdir().unwrap();
        let s = status(d.path());
        assert_eq!(s["drawio"]["wanted"], DRAWIO_VERSION);
        assert!(s["drawio"]["installed"].is_null());
        let z = sample();
        install_from_bytes(d.path(), &z, &sha(&z), "1.0.0").unwrap();
        assert_eq!(status(d.path())["drawio"]["installed"], "1.0.0");
    }

    /// Test réel, facultatif : `NEO_DRAWIO_DIR` désigne un dossier `webapp` de draw.io (par exemple celui du
    /// paquet npm `cryptpad-diagram` déballé). Il est zippé, installé, puis servi.
    #[tokio::test]
    async fn a_real_drawio_webapp_installs_and_is_served() {
        let Some(src) = std::env::var_os("NEO_DRAWIO_DIR") else {
            return;
        };
        fn add(w: &mut zip::ZipWriter<Cursor<Vec<u8>>>, root: &Path, dir: &Path) {
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                let rel = p
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if p.is_dir() {
                    add(w, root, &p);
                } else if p.is_file() {
                    w.start_file(rel, opts).unwrap();
                    w.write_all(&std::fs::read(&p).unwrap()).unwrap();
                }
            }
        }
        let src = PathBuf::from(src);
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        add(&mut w, &src, &src);
        let z = w.finish().unwrap().into_inner();
        let d = tempfile::tempdir().unwrap();
        install_from_bytes(d.path(), &z, &sha(&z), "1.0.0").unwrap();
        let page = get(d.path(), "/studio/drawio/index.html", true, None).await;
        assert_eq!(page.status(), StatusCode::OK);
        let js = get(d.path(), "/studio/drawio/js/app.min.js", true, None).await;
        assert_eq!(js.status(), StatusCode::OK);
        assert_eq!(js.headers()[CONTENT_ENCODING], "gzip");
        assert!(
            body(js).await.len() < 4 * 1024 * 1024,
            "the gzip is far smaller than the 8.7 MB script"
        );
    }
}
