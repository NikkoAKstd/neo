//! `neo plugins` : lecture (liste, détails, capacités, validation, doctor), activation (enable,
//! disable) et sélecteur texte. La logique est dans `neo-plugins` ; ici : arguments, sorties, codes de
//! sortie. Aucun code de plugin n'est exécuté.
//!
//! Installation depuis Git (`install`) et retrait (`remove`) : voir `docs/fr/contributing/security/threat-model-plugins.md`.
//! Non repris pour l'instant (phases suivantes du plan) : `update`, `search`, `browse`, `check-updates`,
//! `pack`, le consentement aux capacités.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use neo_plugins::{
    activate_key, capabilities_text, capability_rows, details_text, discover_all_plugins,
    doctor_plugin, find_plugin_entry, install_plugin, list_json, list_rows, plain_line,
    plugin_aliases, plugin_details, plugin_status, project_plugins_enabled, read_config_doc,
    read_install_metadata, read_selection, remove_user_plugin, running_neo_version,
    unknown_plugin_message, validate_plugin_dir, DiscoveryRoots, InstallEnv, InstallOptions,
    ListFilters, ListRow, ScanFinding, ScanOutcome, ScanVerdict, Status, TreeScanner,
};

use crate::args::PluginsAction;
use crate::engine::home_dir;
use crate::render::{put as put_raw, Sink};
use crate::term::{Input, Terminal};
use crate::ui::Style;
use crate::{cli_err, CliError, Result};

/// Dossier de données et racines de découverte.
pub struct Ctx {
    pub home: PathBuf,
    pub roots: DiscoveryRoots,
    pub cwd: PathBuf,
}

impl Ctx {
    /// neo ne livre aucun plugin : pas de racine « fournis ». Le dossier de projet n'est jamais
    /// scruté par ces commandes (les plugins de projet exigent `NEO_ENABLE_PROJECT_PLUGINS`).
    pub fn new(home: PathBuf, cwd: PathBuf, project_flag: Option<&str>) -> Ctx {
        let project =
            project_plugins_enabled(project_flag).then(|| cwd.join(".neo").join("plugins"));
        Ctx {
            roots: DiscoveryRoots {
                bundled: None,
                user: home.join("plugins"),
                project,
            },
            home,
            cwd,
        }
    }
}

/// Écrit sur stdout, habillé si c'est un terminal (jamais sur un pipe, ni pour le JSON).
fn put(out: &Sink, text: &str) {
    let st = Style::stdout();
    if st.color {
        put_raw(out, &paint(st, text));
    } else {
        put_raw(out, text);
    }
}

fn paint_status(st: Style, s: &str) -> String {
    match s {
        "enabled" => st.green(s),
        "disabled" => st.red(s),
        "not enabled" => st.yellow(s),
        _ => s.to_owned(),
    }
}

/// Colore le texte d'une commande `plugins` ligne par ligne (les formats eux-mêmes ne changent pas).
pub fn paint(st: Style, text: &str) -> String {
    let t = text.trim_start();
    if !st.color || t.starts_with('{') || t.starts_with('[') {
        return text.to_owned();
    }
    let is_details = text.lines().any(|l| l.starts_with("Status: "));
    let mut out = String::with_capacity(text.len() * 2);
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let body = line.trim_end_matches('\n');
        let nl = &line[body.len()..];
        out.push_str(&paint_line(st, body, is_details && i == 0));
        out.push_str(nl);
    }
    out
}

fn paint_line(st: Style, line: &str, title: bool) -> String {
    const HINTS: [&str; 10] = [
        "Compact view:",
        "Interactive toggle:",
        "Enable/disable:",
        "Plugins are opt-in",
        "Install with:",
        "Changes take effect",
        "No plugins",
        "Plugin installed but not enabled",
        "It declares",
        "General plugins unchanged",
    ];
    if title {
        return st.accent(line);
    }
    if line.starts_with("Name ") && line.contains("Status") && line.contains("Description") {
        return st.accent(line);
    }
    for (mark, color) in [("✓", 0), ("✗", 1), ("⚠", 2), ("⊘", 3)] {
        if let Some(rest) = line.strip_prefix(mark) {
            let m = match color {
                0 => st.green(mark),
                1 => st.red(mark),
                2 => st.yellow(mark),
                _ => st.dim(mark),
            };
            return format!("{m}{rest}");
        }
    }
    if HINTS.iter().any(|h| line.starts_with(h)) {
        return st.dim(line);
    }
    if line.starts_with("It needs") || line.starts_with("Capabilities declared but NOT granted") {
        return st.yellow(line);
    }
    match line.trim() {
        "Validation passed." => return st.green(line),
        "Validation failed." => return st.red(line),
        _ => {}
    }
    // neo plugins doctor
    if line.starts_with("Plugin Doctor:") {
        return st.accent(line);
    }
    for (tag, f) in [("  ERROR:", 0), ("  WARN:", 1), ("  OK:", 2)] {
        if let Some(rest) = line.strip_prefix(tag) {
            let t = match f {
                0 => st.red(tag.trim_start()),
                1 => st.yellow(tag.trim_start()),
                _ => st.green(tag.trim_start()),
            };
            return format!("  {t}{rest}");
        }
    }
    // neo plugins show : `Clé: valeur`
    for key in [
        "Status",
        "Source",
        "Key",
        "Kind",
        "Emits",
        "Listens",
        "Capabilities",
    ] {
        if let Some(v) = line.strip_prefix(&format!("{key}: ")) {
            let v = if key == "Status" {
                paint_status(st, v)
            } else {
                v.to_owned()
            };
            return format!("{} {v}", st.dim(&format!("{key}:")));
        }
    }
    // neo plugins capabilities
    if let Some(rest) = line.strip_prefix("  ") {
        if let Some((cap, state)) = rest.split_once(": ") {
            if !cap.contains(' ') {
                let s = if state.starts_with("not granted") {
                    st.yellow(state)
                } else if state.starts_with("granted") {
                    st.green(state)
                } else if state == "(none)" {
                    st.dim(state)
                } else {
                    return line.to_owned();
                };
                return format!(
                    "  {}: {s}",
                    if cap == "declared" {
                        st.dim(cap)
                    } else {
                        cap.to_owned()
                    }
                );
            }
        }
    }
    if !line.starts_with(' ') && line.ends_with(')') && line.contains(" (") && !line.contains("  ")
    {
        return st.accent(line);
    }
    // ligne d'un tableau : le statut après le nom
    for status in ["not enabled", "enabled", "disabled"] {
        if let Some(pos) = line.find(&format!("  {status} ")) {
            let (head, tail) = line.split_at(pos + 2);
            let rest = &tail[status.len()..];
            return format!("{head}{}{rest}", paint_status(st, status));
        }
    }
    line.to_owned()
}

pub async fn run(action: Option<PluginsAction>, term: Arc<dyn Terminal>, out: Sink) -> Result<u8> {
    // Sous `sudo -u neo` (enveloppeur du VPS), le dossier de l'appelant peut être illisible : les chemins relatifs
    // se résolvent alors depuis `/` au lieu de faire échouer toute la commande.
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let ctx = Ctx::new(
        home_dir()?,
        cwd,
        std::env::var("NEO_ENABLE_PROJECT_PLUGINS").ok().as_deref(),
    );
    run_in(&ctx, action, term, out).await
}

/// Dans un shell d'outil (`NEO_TOOL_SANDBOX`), `HOME` est l'espace de travail et non le stock du
/// service : une écriture y créerait un plugin invisible du service et perdu avec l'espace.
fn refuse_in_sandbox(action: &PluginsAction, sandboxed: bool) -> Result<()> {
    let writes = matches!(
        action,
        PluginsAction::Install { .. }
            | PluginsAction::Remove { .. }
            | PluginsAction::Enable { .. }
            | PluginsAction::Disable { .. }
    );
    if sandboxed && writes {
        return Err(cli_err(
            "plugins: install, remove, enable and disable are refused inside the tools sandbox \
             (the plugin would be neither global nor visible to the service). Agent: use the `plugin_install` tool \
             (approval card, enabled by `plugins.install.enabled`); human: run the command \
             from the host (`neo plugins ...`). See docs/fr/contributing/notes/workspaces.md",
        ));
    }
    Ok(())
}

pub async fn run_in(
    ctx: &Ctx,
    action: Option<PluginsAction>,
    term: Arc<dyn Terminal>,
    out: Sink,
) -> Result<u8> {
    if let Some(a) = &action {
        refuse_in_sandbox(a, std::env::var_os(neo_core::SANDBOX_ENV).is_some())?;
    }
    match action {
        None => picker(ctx, term, out).await,
        Some(PluginsAction::List {
            enabled,
            user,
            no_bundled,
            plain,
            json,
        }) => list(
            ctx,
            ListFilters {
                enabled,
                no_bundled: no_bundled || user,
            },
            plain,
            json,
            out,
        ),
        Some(PluginsAction::Show { name }) => show(ctx, &name, out),
        Some(PluginsAction::Capabilities { name }) => capabilities(ctx, name.as_deref(), out),
        Some(PluginsAction::Validate { path, json }) => validate(ctx, &path, json, out),
        Some(PluginsAction::Doctor { target, ci }) => {
            let report = doctor_plugin(&target, running_neo_version(), &ctx.cwd, &ctx.roots);
            put(&out, &format!("{}\n", report.format_text()));
            Ok(u8::from(ci && !report.ok()))
        }
        Some(PluginsAction::Install {
            identifier,
            force,
            reference,
            allow_removed,
            no_deps,
            yes_deps: _,
            enable,
            no_enable,
        }) => {
            let enable = if enable {
                Some(true)
            } else if no_enable {
                Some(false)
            } else {
                None
            };
            install(
                ctx,
                InstallArgs {
                    identifier,
                    force,
                    reference,
                    allow_removed,
                    no_deps,
                    enable,
                },
                term,
                out,
            )
            .await
        }
        Some(PluginsAction::Remove { name }) => remove(ctx, &name, out),
        Some(PluginsAction::Enable { name }) => toggle(ctx, &name, true, out),
        Some(PluginsAction::Disable { name }) => toggle(ctx, &name, false, out),
    }
}

fn entries(ctx: &Ctx) -> Vec<neo_plugins::PluginManifest> {
    let mut diag = neo_plugins::Diagnostics::default();
    discover_all_plugins(&ctx.roots, &mut diag)
}

fn rows(ctx: &Ctx, filters: ListFilters) -> Result<Vec<ListRow>> {
    let meta = read_install_metadata(&ctx.roots.user).map_err(CliError)?;
    Ok(list_rows(
        &entries(ctx),
        &read_selection(&ctx.home),
        &BTreeSet::new(),
        &ctx.roots.user,
        &meta,
        filters,
    ))
}

fn list(ctx: &Ctx, filters: ListFilters, plain: bool, json: bool, out: Sink) -> Result<u8> {
    if entries(ctx).is_empty() {
        put(
            &out,
            "No plugins installed.\nInstall with: neo plugins install owner/repo\n",
        );
        return Ok(0);
    }
    let rows = rows(ctx, filters)?;
    if json {
        put(&out, &format!("{}\n", list_json(&rows)));
        return Ok(0);
    }
    if plain {
        for r in &rows {
            put(&out, &format!("{}\n", plain_line(r)));
        }
        return Ok(0);
    }
    if rows.is_empty() {
        put(&out, "No plugins matched the selected filters.\n");
        return Ok(0);
    }
    let w = |f: fn(&ListRow) -> usize| rows.iter().map(f).max().unwrap_or(0);
    let (wn, wv, ws) = (
        w(|r| r.name.chars().count()).max(4),
        w(|r| r.version.chars().count()).max(7),
        w(|r| r.source.chars().count()).max(6),
    );
    let mut text = format!(
        "{:wn$}  {:11}  {:wv$}  {:ws$}  Description\n",
        "Name", "Status", "Version", "Source"
    );
    for r in &rows {
        text.push_str(&format!(
            "{:wn$}  {:11}  {:wv$}  {:ws$}  {}\n",
            r.name,
            r.status.as_str(),
            r.version,
            r.source,
            crate::util::truncate(&crate::util::one_line(&r.description), 60)
        ));
    }
    text.push_str("\nCompact view: neo plugins list --plain --no-bundled\nInteractive toggle: neo plugins\nEnable/disable: neo plugins enable/disable <name>\nPlugins are opt-in by default — only 'enabled' plugins load.\n");
    put(&out, &text);
    Ok(0)
}

fn show(ctx: &Ctx, name: &str, out: Sink) -> Result<u8> {
    let all = entries(ctx);
    let Some(m) = find_plugin_entry(name, &all) else {
        return Err(CliError(format!(
            "Plugin '{name}' not found.\nList installed plugins: neo plugins list"
        )));
    };
    let sel = read_selection(&ctx.home);
    let status = plugin_status(
        m,
        &sel.enabled.clone().unwrap_or_default(),
        &sel.disabled,
        &BTreeSet::new(),
        &ctx.roots.user,
    );
    put(&out, &details_text(&plugin_details(m, status)));
    Ok(0)
}

fn capabilities(ctx: &Ctx, name: Option<&str>, out: Sink) -> Result<u8> {
    let rows =
        capability_rows(&entries(ctx), &read_config_doc(&ctx.home), name).map_err(CliError)?;
    put(&out, &capabilities_text(&rows));
    Ok(0)
}

fn validate(ctx: &Ctx, path: &str, json: bool, out: Sink) -> Result<u8> {
    let dir = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        ctx.cwd.join(path)
    };
    let report = validate_plugin_dir(&dir, running_neo_version());
    if json {
        put(&out, &format!("{}\n", report.to_json_text()));
    } else {
        let mut text = String::new();
        for (name, ok, detail) in &report.checks {
            text.push_str(&format!(
                "{} {name}{}\n",
                if *ok { "✓" } else { "✗" },
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(" — {detail}")
                }
            ));
        }
        for w in &report.warnings {
            text.push_str(&format!("⚠ {w}\n"));
        }
        text.push_str(if report.ok() {
            "\nValidation passed.\n"
        } else {
            "\nValidation failed.\n"
        });
        put(&out, &text);
    }
    Ok(u8::try_from(report.exit_code()).unwrap_or(1))
}

fn toggle(ctx: &Ctx, name: &str, enable: bool, out: Sink) -> Result<u8> {
    let all = entries(ctx);
    let Some(m) = find_plugin_entry(name, &all) else {
        return Err(CliError(unknown_plugin_message(name, false)));
    };
    let (key, aliases) = (m.key.clone(), plugin_aliases(&m.key, &all));
    let changed = activate_key(&ctx.home, &key, &aliases, enable).map_err(cli_err)?;
    let word = if enable { "enabled" } else { "disabled" };
    if !changed {
        put(&out, &format!("Plugin '{key}' is already {word}.\n"));
        return Ok(0);
    }
    put(
        &out,
        &format!("{} Plugin {key} {word}.\n", if enable { "✓" } else { "⊘" }),
    );
    if enable && !m.capabilities.is_empty() {
        let doc = read_config_doc(&ctx.home);
        let pending = neo_plugins::pending_capabilities(&doc, &key, &m.capabilities);
        if !pending.is_empty() {
            put(&out, &format!(
                "Capabilities declared but NOT granted: {}. Nothing is granted automatically; review with `neo plugins capabilities {key}`.\n",
                pending.join(", ")
            ));
        }
    }
    put(&out, "Changes take effect on next session.\n");
    Ok(0)
}

/// Sans sous-commande : sélecteur texte (numéro pour cocher, Entrée pour valider). Seules les lignes
/// basculées sont écrites ; une interruption n'écrit rien.
async fn picker(ctx: &Ctx, term: Arc<dyn Terminal>, out: Sink) -> Result<u8> {
    let all = entries(ctx);
    if !term.interactive() {
        put(&out, "Interactive mode requires a terminal. Use `neo plugins list`, `enable` and `disable`.\n");
        return Ok(0);
    }
    if all.is_empty() {
        put(
            &out,
            "No plugins installed.\nInstall with: neo plugins install owner/repo\n",
        );
        return Ok(0);
    }
    let sel = read_selection(&ctx.home);
    let enabled = sel.enabled.clone().unwrap_or_default();
    let initial: BTreeSet<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            plugin_status(
                m,
                &enabled,
                &sel.disabled,
                &BTreeSet::new(),
                &ctx.roots.user,
            ) == Status::Enabled
        })
        .map(|(i, _)| i)
        .collect();
    let mut chosen = initial.clone();
    loop {
        let mut text = String::from("\n  Plugins — toggle by number, Enter to confirm.\n\n");
        for (i, m) in all.iter().enumerate() {
            let label = if m.description.is_empty() {
                m.name.clone()
            } else {
                format!(
                    "{} — {}",
                    m.name,
                    crate::util::truncate(&crate::util::one_line(&m.description), 60)
                )
            };
            text.push_str(&format!(
                "  [{}] {:>2}. {label}{}\n",
                if chosen.contains(&i) { "✓" } else { " " },
                i + 1,
                if m.source == neo_plugins::Source::Bundled {
                    " [bundled]"
                } else {
                    ""
                }
            ));
        }
        term.say(&text);
        match term
            .read_line("  Toggle # (or Enter to confirm): ", false)
            .await
        {
            Input::Line(l) if l.trim().is_empty() => break,
            Input::Line(l) => {
                if let Ok(n) = l.trim().parse::<usize>() {
                    if (1..=all.len()).contains(&n) && !chosen.remove(&(n - 1)) {
                        chosen.insert(n - 1);
                    }
                }
            }
            Input::Interrupted | Input::Eof => {
                put(&out, "Cancelled: nothing saved.\n");
                return Ok(0);
            }
        }
    }
    let (on, off): (Vec<usize>, Vec<usize>) = (
        chosen.difference(&initial).copied().collect(),
        initial.difference(&chosen).copied().collect(),
    );
    for (indices, enable) in [(&on, true), (&off, false)] {
        for &i in indices {
            let key = all[i].key.clone();
            activate_key(&ctx.home, &key, &plugin_aliases(&key, &all), enable).map_err(cli_err)?;
        }
    }
    if on.is_empty() && off.is_empty() {
        put(&out, "General plugins unchanged.\n");
    } else {
        put(&out, &format!("✓ General plugins: {} turned on, {} turned off.\nChanges take effect on next session.\n", on.len(), off.len()));
    }
    Ok(0)
}

// ── installation et retrait ──────────────────────────────────────────────────

struct InstallArgs {
    identifier: String,
    force: bool,
    reference: Option<String>,
    allow_removed: bool,
    no_deps: bool,
    enable: Option<bool>,
}

/// Branche le scanner du hub de skills derrière l'interface d'analyse des plugins (celui des skills). Les constats de TAILLE (trop de fichiers, fichier ou arbre gros) sont écartés : l'installeur
/// applique ses propres plafonds, plus larges que ceux d'un skill.
struct GuardScanner;

impl TreeScanner for GuardScanner {
    fn scan(&self, files: &[(String, Vec<u8>)]) -> ScanOutcome {
        use neo_extensions::skills::guard::{scan_plugin_tree, verdict_of, Verdict};
        let findings = scan_plugin_tree(files);
        let verdict = match verdict_of(&findings) {
            Verdict::Safe => ScanVerdict::Safe,
            Verdict::Caution => ScanVerdict::Caution,
            Verdict::Dangerous => ScanVerdict::Dangerous,
        };
        ScanOutcome {
            verdict,
            findings: findings
                .into_iter()
                .map(|f| ScanFinding {
                    pattern_id: f.pattern_id,
                    severity: f.severity.as_str().into(),
                    file: f.file,
                    line: u32::try_from(f.line).unwrap_or(0),
                    description: f.description,
                })
                .collect(),
        }
    }
}

fn scan_report(o: &ScanOutcome) -> String {
    let mut t = format!("⚠ Security scan: {}\n", o.verdict.as_str());
    for f in &o.findings {
        t.push_str(&format!(
            "  [{}] {} — {}{} ({})\n",
            f.severity,
            f.pattern_id,
            f.file,
            if f.line > 0 {
                format!(":{}", f.line)
            } else {
                String::new()
            },
            f.description
        ));
    }
    t
}

fn clone_timeout(ctx: &Ctx) -> std::time::Duration {
    let v = read_config_doc(&ctx.home)
        .get("plugins")
        .and_then(|p| p.get("clone_timeout_seconds"))
        .and_then(serde_json::Value::as_u64);
    std::time::Duration::from_secs(v.filter(|s| (1..=3600).contains(s)).unwrap_or(300))
}

async fn install(ctx: &Ctx, a: InstallArgs, term: Arc<dyn Terminal>, out: Sink) -> Result<u8> {
    let id = a.identifier.trim().to_string();
    if !id.contains('/') && !id.contains(':') {
        return Err(CliError(format!(
            "'{id}' looks like a catalog name, and catalog installs are not available yet. Install from Git instead: `neo plugins install owner/repo` or a Git URL."
        )));
    }
    term.say("Warning: custom (unreviewed) source — not from the Neo catalog.\n");
    if a.allow_removed {
        term.say("WARNING: --allow-removed set — skipping the catalog kill-list check. This plugin may have been removed for security reasons.\n");
    }
    let mut opts = InstallOptions::new(id);
    opts.force = a.force;
    opts.reference = a.reference.clone();
    opts.allow_removed = a.allow_removed;
    opts.clone_timeout = clone_timeout(ctx);
    let (plugins_dir, version) = (ctx.roots.user.clone(), running_neo_version());
    let (handle, t2) = (tokio::runtime::Handle::current(), term.clone());
    let outcome = tokio::task::spawn_blocking(move || {
        let ask = |o: &ScanOutcome| -> bool {
            if !t2.interactive() {
                return false;
            }
            t2.say(&scan_report(o));
            matches!(handle.block_on(t2.read_line("  Install anyway? Only continue if you trust the source. [y/N]: ", false)), Input::Line(l) if matches!(l.trim().to_lowercase().as_str(), "y" | "yes"))
        };
        install_plugin(&opts, &InstallEnv { plugins_dir: &plugins_dir, neo_version: version, scanner: &GuardScanner, scan_decision: Some(&ask), removal: None })
    })
    .await
    .map_err(cli_err)?
    .map_err(|e| {
        let mut m = e.message.clone();
        if let Some(scan) = &e.scan {
            m = format!("Blocked: {m}\n{}", scan_report(scan).trim_end());
        }
        CliError(m)
    })?;
    if outcome.insecure_scheme {
        term.say("Warning: using an insecure or local URL scheme. Prefer https:// or git@ for production installs.\n");
    }
    for w in &outcome.warnings {
        term.say(&format!("Warning: {w}\n"));
    }
    put(
        &out,
        &format!(
            "✓ Installed {} ({}) at {}\n",
            outcome.name,
            outcome.revision.chars().take(8).collect::<String>(),
            outcome.target.display()
        ),
    );
    if let Some(b) = &outcome.backup {
        put(
            &out,
            &format!(
                "The replaced tree was kept in {} (your own files are there).\n",
                b.display()
            ),
        );
    }
    let missing: Vec<String> = outcome
        .manifest
        .get("requires_env")
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|e| {
                    e.as_str().map(String::from).or_else(|| {
                        e.get("name")
                            .and_then(serde_json::Value::as_str)
                            .map(String::from)
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let missing: Vec<String> = missing
        .into_iter()
        .filter(|n| {
            neo_store::config::read_secret(&ctx.home, n).is_none() && std::env::var_os(n).is_none()
        })
        .collect();
    if !missing.is_empty() {
        put(&out, &format!("It needs these environment variables (secrets, never asked here): {}. Add them to {}.\n", missing.join(", "), ctx.home.join(".env").display()));
    }
    if !a.no_deps
        && outcome
            .manifest
            .get("python_dependencies")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|d| !d.is_empty())
    {
        put(
            &out,
            "It declares Python dependencies; neo never installs them.\n",
        );
    }
    let enable = match a.enable {
        Some(e) => e,
        None if term.interactive() => {
            matches!(term.read_line(&format!("  Enable '{}' now? [y/N]: ", outcome.name), false).await, Input::Line(l) if matches!(l.trim().to_lowercase().as_str(), "y" | "yes"))
        }
        None => false,
    };
    if enable {
        return toggle(ctx, &outcome.name, true, out);
    }
    put(
        &out,
        &format!(
            "Plugin installed but not enabled. Run `neo plugins enable {}` to activate.\n",
            outcome.name
        ),
    );
    Ok(0)
}

fn remove(ctx: &Ctx, name: &str, out: Sink) -> Result<u8> {
    let all = entries(ctx);
    let Some(m) = find_plugin_entry(name, &all) else {
        return Err(CliError(unknown_plugin_message(name, true)));
    };
    if m.source == neo_plugins::Source::Bundled {
        return Err(CliError(unknown_plugin_message(name, true)));
    }
    let Some(target) = m.path.clone() else {
        return Err(CliError(unknown_plugin_message(name, true)));
    };
    let r = remove_user_plugin(&ctx.home, &ctx.roots.user, name, &target, &all)
        .map_err(|e| CliError(format!("Could not remove plugin '{name}': {e}")))?;
    put(
        &out,
        &format!(
            "✗ Plugin {name} removed from {}\n",
            ctx.roots.user.display()
        ),
    );
    if r.cleared_memory_provider {
        put(
            &out,
            "memory.provider pointed at this plugin and was reset.\n",
        );
    }
    Ok(0)
}

#[cfg(test)]
mod paint_tests {
    use super::*;

    fn strip(s: &str) -> String {
        let mut o = String::new();
        let mut it = s.chars();
        while let Some(c) = it.next() {
            if c == '\x1b' {
                for n in it.by_ref() {
                    if n == 'm' {
                        break;
                    }
                }
            } else {
                o.push(c);
            }
        }
        o
    }

    #[test]
    fn painting_never_changes_the_text() {
        let samples = [
            "Name   Status       Version  Source  Description\nacme   enabled      1.0.0    user    A plugin\nbeta   not enabled  0.1.0    user    B\n\nCompact view: neo plugins list --plain\n",
            "acme v1.0.0\nA plugin\nStatus: enabled\nSource: user\nKey: acme\nKind: standalone\nEmits: (none)\nListens: (none)\n",
            "acme (user)\n  declared: (none)\n  net: not granted\n  fs: granted\n",
            "✓ manifest — ok\n✗ bad — no\n⚠ careful\n\nValidation failed.\n",
            "Plugin Doctor: /x\n  ERROR: nope\n  WARN: hmm\n  OK: fine\n",
            "⊘ Plugin acme disabled.\nChanges take effect on next session.\n",
        ];
        for s in samples {
            assert_eq!(strip(&paint(Style::fixed(true), s)), s);
            assert_eq!(paint(Style::fixed(false), s), s);
        }
    }

    #[test]
    fn json_is_never_painted() {
        let j = "[{\"name\":\"a\",\"status\":\"enabled\"}]\n";
        assert_eq!(paint(Style::fixed(true), j), j);
    }

    #[test]
    fn statuses_are_colored() {
        let c = paint(
            Style::fixed(true),
            "acme  enabled  1.0\nbeta  disabled  1.0\n",
        );
        assert!(c.contains("\x1b[32menabled") && c.contains("\x1b[31mdisabled"));
    }
}

#[cfg(test)]
mod sandbox_tests {
    use super::*;

    #[test]
    fn writes_are_refused_in_sandbox_only() {
        let rm = PluginsAction::Remove { name: "x".into() };
        assert!(refuse_in_sandbox(&rm, true).is_err());
        assert!(refuse_in_sandbox(&rm, false).is_ok());
        let show = PluginsAction::Show { name: "x".into() };
        assert!(refuse_in_sandbox(&show, true).is_ok());
    }
}
