//! `neo studio status` et `neo studio install drawio|mermaid|excalidraw|ffmpeg` : les éditeurs du Studio (voir
//! `docs/web/studio.md`). Tout le travail est dans `neo_server::studio` ;
//! ici : arguments et sorties. L'installation télécharge la release officielle de jgraph (ou prend un
//! `draw.war` local, ou un dossier d'archives npm, avec `--from`) et vérifie son empreinte SHA-256 avant de l'extraire.

use std::path::PathBuf;

use neo_server::studio::{self, Source};

use crate::args::StudioAction;
use crate::engine::home_dir;
use crate::render::{put, Sink};
use crate::{cli_err, Result};

pub async fn run(action: StudioAction, out: Sink) -> Result<u8> {
    run_in(&home_dir()?, action, out).await
}

/// [`run`] sur un dossier de données explicite.
pub async fn run_in(home: &std::path::Path, action: StudioAction, out: Sink) -> Result<u8> {
    match action {
        StudioAction::Status { json } => {
            let st = studio::status(home);
            if json {
                put(&out, &format!("{st}\n"));
            } else {
                for ed in studio::Editor::ALL {
                    let d = &st[ed.id()];
                    let (label, want) = (ed.label(), ed.wanted());
                    let line = match d["installed"].as_str() {
                        Some(v) if v == want => format!("{label} {v} : installed\n"),
                        Some(v) => {
                            format!("{label} {v} : installed (this server installs {want})\n")
                        }
                        None => format!(
                            "{label} : not installed (neo studio install {}, version {want})\n",
                            ed.id()
                        ),
                    };
                    put(&out, &line);
                }
            }
            let mcp = neo_server::drawio_mcp::status(home);
            match mcp["installed"].as_str() {
                Some(v) => put(&out, &format!("draw.io MCP server {v} : installed\n")),
                None => put(
                    &out,
                    &format!(
                        "draw.io MCP server : not installed (neo studio install drawio-mcp, version {})\n",
                        neo_server::drawio_mcp::WANTED
                    ),
                ),
            }
            Ok(0)
        }
        StudioAction::Install { editor, from } => {
            if editor == "drawio-mcp" {
                return install_mcp(home, from, out).await;
            }
            let Some(ed) = studio::Editor::parse(&editor) else {
                return Err(cli_err(
                    "the editors to install are: drawio, mermaid, excalidraw, ffmpeg, drawio-mcp",
                ));
            };
            let source = match from {
                Some(p) => Source::File(PathBuf::from(p)),
                None => {
                    let (what, size) = match ed {
                        studio::Editor::Drawio => ("github.com", "about 50 MB"),
                        studio::Editor::Mermaid => ("registry.npmjs.org", "about 5 MB"),
                        studio::Editor::Excalidraw => ("registry.npmjs.org", "about 12 MB"),
                        studio::Editor::Ffmpeg => ("registry.npmjs.org", "about 21 MB"),
                    };
                    put(
                        &out,
                        &format!(
                            "Downloading {} {} ({size}) from {what}…\n",
                            ed.label(),
                            ed.wanted()
                        ),
                    );
                    Source::Download
                }
            };
            let v = studio::install(home, ed, source).await.map_err(cli_err)?;
            put(
                &out,
                &format!(
                    "{} {v} installed in {}\n",
                    ed.label(),
                    studio::editor_dir(home, ed).display()
                ),
            );
            Ok(0)
        }
    }
}

/// `neo studio install drawio-mcp` : le serveur MCP officiel de draw.io (npm, version épinglée) et son entrée
/// `mcp_servers.drawio`. `--from` : un cache npm local (réseau fermé).
async fn install_mcp(home: &std::path::Path, from: Option<String>, out: Sink) -> Result<u8> {
    use neo_server::drawio_mcp as m;
    if from.is_none() {
        put(
            &out,
            "Nothing to install here: the MCP daemon downloads the pinned package itself (npx) at its first start.\n",
        );
    } else {
        put(
            &out,
            "Installing the draw.io MCP server from a local npm cache (offline)…\n",
        );
    }
    let local = from.is_some();
    let v = m::install(home, from.map(PathBuf::from))
        .await
        .map_err(cli_err)?;
    if local {
        put(
            &out,
            &format!(
                "draw.io MCP server {v} installed in {}\n",
                m::dir(home).display()
            ),
        );
    }
    if m::declare(home, local).await.map_err(cli_err)? {
        put(
            &out,
            "Declared as mcp_servers.drawio (approval required; the online open_drawio_* tools are excluded). \
             Restart the daemon, or open a new conversation if it is running, to use it.\n",
        );
    } else {
        put(&out, "mcp_servers.drawio already exists: left unchanged.\n");
    }
    Ok(0)
}
