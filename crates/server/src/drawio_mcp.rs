//! Le serveur MCP officiel de draw.io (`@drawio/mcp`, de jgraph), installé en un clic : `npm ci --ignore-scripts`
//! d'une version épinglée (`package.json` + `package-lock.json` embarqués, donc tout l'arbre de dépendances est
//! figé et vérifié par les empreintes `integrity` du verrou) dans `<données>/studio/drawio-mcp/`, puis la
//! déclaration de l'entrée `mcp_servers.drawio` (commande `node`, chemin absolu, approbation requise).
//! Il demande Node ≥ 18.14 sur la machine ; sinon l'erreur le dit en clair.
//!
//! Les trois outils `open_drawio_*` ouvrent l'éditeur en ligne (app.diagrams.net) : ils sont exclus de l'entrée
//! (`tools.exclude`), les fichiers `.drawio` se lisent et s'écrivent localement par les autres outils.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Value};

/// La version de `@drawio/mcp` installée (celle du verrou embarqué).
pub const WANTED: &str = neo_core::mcp_builtin::DRAWIO_MCP_VERSION;
/// Le nom de l'entrée dans `mcp_servers`.
pub const SERVER_NAME: &str = "drawio";
/// Outils qui ouvrent l'éditeur en ligne : jamais exposés par l'entrée déclarée ici.
pub const EXCLUDED_TOOLS: [&str; 3] = ["open_drawio_xml", "open_drawio_csv", "open_drawio_mermaid"];

const PACKAGE_JSON: &str = include_str!("../assets/studio/drawio-mcp/package.json");
const PACKAGE_LOCK: &str = include_str!("../assets/studio/drawio-mcp/package-lock.json");
const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);

enum State {
    Idle,
    Installing,
    Failed(String),
}
static STATE: Mutex<State> = Mutex::new(State::Idle);

/// Où trouver `npx` pour l'entrée déclarée. Le démon MCP télécharge et lance lui-même le paquet, dans son propre
/// dossier et sous son propre compte : c'est la seule façon qui marche quand ce démon tourne sous un autre compte
/// (`neo-mcp.service`) ou dans un autre conteneur, et ce lancement exact fait partie de la liste fermée que le
/// démon accepte sans `--allow-launchers` (`neo_core::mcp_builtin`). À défaut de `npx` ici (le démon peut
/// tourner ailleurs), son emplacement usuel.
pub fn launcher_path() -> PathBuf {
    find_program("npx").unwrap_or_else(|| PathBuf::from("/usr/bin/npx"))
}

/// Le paquet de draw.io dans la liste fermée.
pub fn drawio() -> &'static neo_core::mcp_builtin::Pkg {
    neo_core::mcp_builtin::package_for_server(SERVER_NAME).expect("drawio is in PACKAGES")
}

/// L'entrée `mcp_servers.<server>` d'un paquet de la liste fermée en mode lanceur :
/// `npx -y <paquet>@<version par défaut>`, approbation requise, outils en ligne exclus.
pub fn launcher_entry(pkg: &neo_core::mcp_builtin::Pkg, npx: &Path) -> Value {
    json!({
        "command": npx.to_string_lossy(),
        "args": pkg.default_args(),
        "enabled": true,
        "require_approval": true,
        "tools": {"exclude": pkg.exclude},
    })
}

/// La version que déclare `mcp_servers.<server>`, si l'entrée est bien le lancement `npx` de Neo.
pub fn declared_version(home: &Path, server: &str) -> Option<String> {
    let cfg = neo_store::config::Config::load(home).ok()?;
    let e = cfg.mcp_servers.get(server)?;
    let cmd = e.command.as_deref()?;
    if !neo_core::mcp_builtin::is_builtin_launch(cmd, &e.args) {
        return None;
    }
    neo_core::mcp_builtin::builtin_of(cmd, &e.args).map(|(_, v)| v.to_owned())
}

/// La dernière version publiée au registre npm (`registry.npmjs.org`, seul hôte joignable).
pub async fn latest_version(package: &str) -> Result<String, String> {
    use neo_tools::daemon::web::fetch::{fetch_bytes_with, Policy, SystemResolver};
    let policy = Policy::strict_for_hosts(vec!["registry.npmjs.org".to_owned()]);
    let got = fetch_bytes_with(
        &format!(
            "https://registry.npmjs.org/{}/latest",
            package.replace('/', "%2f")
        ),
        30,
        256 * 1024,
        &policy,
        &SystemResolver,
    )
    .await
    .map_err(|e| format!("cannot reach the npm registry ({e})"))?;
    let v: Value = serde_json::from_slice(&got.bytes).map_err(|_| "unreadable registry answer")?;
    let version = v["version"].as_str().unwrap_or_default().to_owned();
    if neo_core::mcp_builtin::is_plain_version(&version) {
        Ok(version)
    } else {
        Err(format!(
            "the latest version ({version:?}) is not a plain x.y.z number"
        ))
    }
}

/// Dossier d'installation.
pub fn dir(data_dir: &Path) -> PathBuf {
    crate::studio::studio_dir(data_dir).join("drawio-mcp")
}

/// Le fichier d'entrée du serveur, une fois installé.
pub fn entry_file(data_dir: &Path) -> PathBuf {
    dir(data_dir)
        .join("node_modules")
        .join("@drawio")
        .join("mcp")
        .join("src")
        .join("index.js")
}

/// La version installée (lue dans le `package.json` du paquet), si le fichier d'entrée existe.
pub fn installed(data_dir: &Path) -> Option<String> {
    if !entry_file(data_dir).is_file() {
        return None;
    }
    let raw = std::fs::read_to_string(
        dir(data_dir)
            .join("node_modules")
            .join("@drawio")
            .join("mcp")
            .join("package.json"),
    )
    .ok()?;
    serde_json::from_str::<Value>(&raw)
        .ok()?
        .get("version")?
        .as_str()
        .map(str::to_owned)
}

/// Cherche un exécutable dans le `PATH` (chemin absolu).
pub fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        // Le lien symbolique tel quel : `npx` résolu donnerait `npx-cli.js`, qui n'est plus un lanceur reconnu.
        .find(|p| p.is_file())
}

/// `(majeure, mineure)` d'une sortie `node --version` (`v22.3.0`).
pub fn parse_node_version(s: &str) -> Option<(u32, u32)> {
    let mut it = s.trim().trim_start_matches('v').split('.');
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

/// `node` utilisable (≥ 18.14) : son chemin absolu.
async fn usable_node() -> Result<PathBuf, String> {
    let node = find_program("node").ok_or(
        "Node.js is not installed on this machine (version 18.14 or later is required: https://nodejs.org)",
    )?;
    let out = tokio::process::Command::new(&node)
        .arg("--version")
        .output()
        .await
        .map_err(|e| format!("cannot run node: {e}"))?;
    let v = String::from_utf8_lossy(&out.stdout).to_string();
    match parse_node_version(&v) {
        Some(ver) if ver >= (18, 14) => Ok(node),
        _ => Err(format!(
            "Node.js {} is too old (version 18.14 or later is required)",
            v.trim()
        )),
    }
}

/// Ce que `GET /api/studio` et `neo studio status` rapportent.
pub fn status(data_dir: &Path) -> Value {
    let (state, error) = match &*STATE.lock().unwrap() {
        State::Idle => ("idle", None),
        State::Installing => ("installing", None),
        State::Failed(m) => ("failed", Some(m.clone())),
    };
    json!({
        "wanted": WANTED,
        "installed": installed(data_dir),
        "state": state,
        "error": error,
        "node": find_program("node").is_some(),
        "declared": declared_version(data_dir, SERVER_NAME),
    })
}

/// L'entrée `mcp_servers.drawio` à déclarer pour une installation donnée.
pub fn entry(node: &Path, data_dir: &Path) -> Value {
    json!({
        "command": node.to_string_lossy(),
        "args": [entry_file(data_dir).to_string_lossy()],
        "enabled": true,
        "require_approval": true,
        "tools": {"exclude": EXCLUDED_TOOLS},
    })
}

/// Installe le paquet ; rend sa version. `from` : un cache npm local (réseau fermé, `--offline`).
/// Une seule installation à la fois.
pub async fn install(data_dir: &Path, from: Option<PathBuf>) -> Result<String, String> {
    {
        let mut st = STATE.lock().unwrap();
        if matches!(*st, State::Installing) {
            return Err("an installation is already running".into());
        }
        *st = State::Installing;
    }
    let result = install_inner(data_dir, from).await;
    *STATE.lock().unwrap() = match &result {
        Ok(_) => State::Idle,
        Err(m) => State::Failed(m.clone()),
    };
    result
}

async fn install_inner(data_dir: &Path, from: Option<PathBuf>) -> Result<String, String> {
    // Par défaut rien à installer ici : le démon MCP télécharge le paquet à son premier démarrage (`npx`).
    // L'installation locale ne sert qu'hors ligne (`--from <cache npm>`), pour un démon qui lit ce dossier.
    if from.is_none() {
        return Ok(WANTED.to_owned());
    }
    usable_node().await?;
    let npm = find_program("npm").ok_or("npm is not installed (it comes with Node.js)")?;
    let target = dir(data_dir);
    std::fs::create_dir_all(&target)
        .map_err(|e| format!("cannot create {}: {e}", target.display()))?;
    std::fs::write(target.join("package.json"), PACKAGE_JSON).map_err(|e| e.to_string())?;
    std::fs::write(target.join("package-lock.json"), PACKAGE_LOCK).map_err(|e| e.to_string())?;
    let mut cmd = tokio::process::Command::new(&npm);
    cmd.current_dir(&target)
        .args([
            "ci",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--loglevel=error",
        ])
        .stdin(std::process::Stdio::null())
        // Le compte du serveur n'a pas toujours un `~/.npm` en écriture (EACCES) : cache et journaux restent
        // dans le dossier d'installation.
        .env("npm_config_cache", target.join(".npm-cache"))
        .env("npm_config_logs_dir", target.join(".npm-logs"))
        .env("npm_config_update_notifier", "false")
        .kill_on_drop(true);
    if let Some(cache) = from {
        cmd.arg("--offline").arg("--cache").arg(cache);
    }
    // npm lance `node` : le dossier de celui qu'on a vérifié doit être dans le PATH.
    let out = tokio::time::timeout(INSTALL_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "npm took too long (10 minutes)".to_string())?
        .map_err(|e| format!("cannot run npm: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: String = err
            .lines()
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        return Err(format!("npm ci failed: {}", tail.trim()));
    }
    installed(data_dir)
        .ok_or_else(|| "the package was installed but its entry file is missing".into())
}

/// Déclare `mcp_servers.drawio` si l'entrée n'existe pas encore (on n'écrase jamais celle de l'administrateur).
/// `local_install` : le paquet a été installé ici (`--from`), l'entrée lance ce `node` ; sinon `npx` épinglé.
/// Rend `true` quand elle vient d'être écrite. L'appelant recharge le pool MCP.
pub async fn declare(home: &Path, local_install: bool) -> Result<bool, String> {
    let node = if local_install {
        usable_node().await?
    } else {
        PathBuf::new()
    };
    let home = home.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let cfg = neo_store::config::Config::load(&home).map_err(|e| e.to_string())?;
        if cfg.mcp_servers.contains_key(SERVER_NAME) {
            return Ok(false);
        }
        let e = if local_install {
            entry(&node, &home)
        } else {
            launcher_entry(drawio(), &launcher_path())
        };
        neo_store::config_edit::set_as_owner(
            &home,
            &format!("mcp_servers.{SERVER_NAME}"),
            &neo_store::config_edit::EditOp::Set(e),
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_versions_are_parsed() {
        assert_eq!(parse_node_version("v22.3.0\n"), Some((22, 3)));
        assert_eq!(parse_node_version("18.14.1"), Some((18, 14)));
        assert_eq!(parse_node_version("nope"), None);
        assert!(parse_node_version("v18.13.0").unwrap() < (18, 14));
    }

    #[test]
    fn the_lock_pins_the_wanted_version_with_integrity() {
        let lock: Value = serde_json::from_str(PACKAGE_LOCK).unwrap();
        assert_eq!(
            lock["packages"]["node_modules/@drawio/mcp"]["version"],
            WANTED
        );
        for (k, p) in lock["packages"].as_object().unwrap() {
            if !k.is_empty() {
                assert!(
                    p["integrity"].as_str().unwrap_or("").starts_with("sha512-"),
                    "{k}"
                );
            }
        }
    }

    #[test]
    fn the_launcher_entry_is_valid_without_allow_launchers() {
        let e = launcher_entry(drawio(), Path::new("/usr/bin/npx"));
        assert_eq!(e["args"][1], format!("@drawio/mcp@{WANTED}"));
        let parsed: neo_store::config::McpServerEntry = serde_json::from_value(e).unwrap();
        // Le lancement épinglé est dans la liste fermée : accepté même sans `mcp.allow_launchers`.
        neo_store::config::validate_mcp_server(SERVER_NAME, &parsed, false).unwrap();
        let mut other = parsed.clone();
        other.args[1] = "@drawio/mcp@latest".into();
        assert!(neo_store::config::validate_mcp_server(SERVER_NAME, &other, false).is_err());
    }

    #[test]
    fn the_entry_runs_node_on_an_absolute_file_and_hides_the_online_tools() {
        let e = entry(Path::new("/usr/bin/node"), Path::new("/data"));
        assert_eq!(e["command"], "/usr/bin/node");
        assert!(e["args"][0]
            .as_str()
            .unwrap()
            .ends_with("@drawio/mcp/src/index.js"));
        assert_eq!(e["require_approval"], true);
        assert_eq!(e["tools"]["exclude"].as_array().unwrap().len(), 3);
        // L'entrée est acceptée telle quelle par la validation de la configuration.
        let parsed: neo_store::config::McpServerEntry = serde_json::from_value(e).unwrap();
        neo_store::config::validate_mcp_server(SERVER_NAME, &parsed, false).unwrap();
    }
}
