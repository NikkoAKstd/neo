//! `neo export-agent` and `neo preview-agent`: the archive of one agent, as the editor makes and reads it.

use std::io::Write;
use std::path::{Path, PathBuf};

use neo_store::config::Config;
use serde_json::Value;

use crate::render::{put, Sink};
use crate::{cli_err, CliError, Result};

fn config(home: &Path) -> Result<Config> {
    Config::load(home).map_err(cli_err)
}

pub(crate) fn export(home: &Path, name: &str, output: Option<PathBuf>, out: Sink) -> Result<u8> {
    let (name, bytes) = neo_server::rest::export_agent(&config(home)?, name).map_err(CliError)?;
    let path = output.unwrap_or_else(|| PathBuf::from(format!("{name}.neo-agent.tar")));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| CliError(format!("{}: {e}", path.display())))?;
    file.write_all(&bytes).map_err(cli_err)?;
    put(&out, &format!("{}\n", path.display()));
    Ok(0)
}

/// The preview as lines a person reads; `true` when something is missing here.
fn lines(v: &Value) -> (String, bool) {
    let list = |v: &Value| -> Vec<String> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let name = v["name"].as_str().unwrap_or_default();
    let mut text = match v["exists"].as_bool() {
        Some(true) => format!("agent `{name}`: already here\n"),
        _ => format!("agent `{name}`: not here\n"),
    };
    for f in v["files"].as_array().into_iter().flatten() {
        let status = f["status"].as_str().unwrap_or_default().replace('_', " ");
        text.push_str(&format!(
            "  {status:<9} {}\n",
            f["path"].as_str().unwrap_or_default()
        ));
    }
    let secrets = list(&v["needs"]["secrets"]);
    if !secrets.is_empty() {
        text.push_str(&format!("secrets it reads: {}\n", secrets.join(", ")));
    }
    let mut missing = false;
    for (key, label) in [
        ("models", "missing models"),
        ("folders", "missing folders"),
        ("mcp_servers", "missing MCP servers"),
    ] {
        let absent = list(&v["missing"][key]);
        if !absent.is_empty() {
            missing = true;
            text.push_str(&format!("{label}: {}\n", absent.join(", ")));
        }
    }
    (text, missing)
}

pub(crate) fn check(folder: &Path, out: Sink) -> Result<u8> {
    let v = neo_server::rest::check_agent_folder(folder).map_err(CliError)?;
    let count = v["files"].as_array().map_or(0, Vec::len);
    let mut text = format!("{}: valid, {count} file(s)\n", folder.display());
    for (key, label) in [
        ("models", "models"),
        ("mcp_servers", "MCP servers"),
        ("secrets", "secrets"),
        ("folders", "folders"),
    ] {
        let all: Vec<&str> = v["needs"][key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if !all.is_empty() {
            text.push_str(&format!("needs {label}: {}\n", all.join(", ")));
        }
    }
    put(&out, &text);
    Ok(0)
}

/// The changed lines of the files of the preview `v`, without what would move the terminal.
fn diffs(v: &Value) -> String {
    v["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["diff"].as_str())
        .flat_map(str::chars)
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

pub(crate) fn preview(home: &Path, file: &Path, json: bool, diff: bool, out: Sink) -> Result<u8> {
    let bytes = std::fs::read(file).map_err(|e| CliError(format!("{}: {e}", file.display())))?;
    let v = neo_server::rest::examine_agent_file(&config(home)?, &bytes).map_err(CliError)?;
    let (mut text, missing) = lines(&v);
    if diff {
        text.push_str(&diffs(&v));
    }
    put(&out, &if json { format!("{v}\n") } else { text });
    Ok(if missing { 2 } else { 0 })
}

pub(crate) fn import(
    home: &Path,
    file: &Path,
    update: bool,
    models: &[String],
    out: Sink,
) -> Result<u8> {
    let models = models
        .iter()
        .map(|m| match m.split_once('=') {
            Some((old, new)) if !old.is_empty() && !new.is_empty() => {
                Ok((old.to_owned(), new.to_owned()))
            }
            _ => Err(CliError(format!("--model {m}: write it `old=new`"))),
        })
        .collect::<Result<std::collections::BTreeMap<_, _>>>()?;
    let bytes = std::fs::read(file).map_err(|e| CliError(format!("{}: {e}", file.display())))?;
    let v = neo_server::rest::import_agent_file(&config(home)?, &bytes, update, &models)
        .map_err(CliError)?;
    let list = |v: &Value| -> String {
        let all: Vec<&str> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        all.join(", ")
    };
    let name = v["name"].as_str().unwrap_or_default();
    put(
        &out,
        &format!(
            "agent `{name}` {}: {}\n",
            if v["updated"] == true {
                "updated"
            } else {
                "created"
            },
            list(&v["written"])
        ),
    );
    let replaced = list(&v["replaced"]);
    if !replaced.is_empty() {
        put(
            &out,
            &format!(
                "replaced: {replaced} (the previous files are in the `before-import` folder of the agent)\n"
            ),
        );
    }
    let left = list(&v["left"]);
    if !left.is_empty() {
        put(
            &out,
            &format!("left out (rights, skills and assets are set by hand): {left}\n"),
        );
    }
    // The agent is installed all the same: say what will not work.
    for (what, said) in [
        ("models", "models it names that this server does not have"),
        ("folders", "folders it opens that this server does not have"),
        (
            "mcp_servers",
            "MCP servers it uses that this server does not have",
        ),
    ] {
        let names = list(&v["missing"][what]);
        if !names.is_empty() {
            put(&out, &format!("missing: {said}: {names}\n"));
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::lines;

    #[test]
    fn a_missing_model_is_said_and_counted() {
        let v = serde_json::json!({"name": "lawyer", "exists": false, "files": [{"path": "SOUL.md", "status": "new"}],
            "needs": {"secrets": []}, "missing": {"models": ["big"], "folders": []}});
        let (text, missing) = lines(&v);
        assert!(
            missing && text.contains("missing models: big") && text.contains("SOUL.md"),
            "{text}"
        );
    }
}
