//! Les commandes : `chat` (par défaut), `sessions`, `config`, `version`.

use std::io::Read;
use std::sync::Arc;

use neo_server::trace_timeline::traces;
use neo_store::config::CONFIG_FILE;
use neo_store::{
    ArchivedFilter, MessageOrder, Role, SessionId, SessionOrder, SessionPatch, SessionQuery,
    SourceFilter, Store,
};

use crate::acp::install;
use crate::args::{
    AcpAction, AcpArgs, AcpTools, ChatArgs, ChatTools, Cli, Command, ConfigAction, McpAction,
    SessionsAction, SkillsAction,
};
use tokio_util::sync::CancellationToken;

use crate::chat::{Chat, ChatOpts, TurnEnd};
use crate::engine::{home_dir, Engine, Tools};
use crate::json_out::InputFormat;
use crate::render::{put, Sink};
use crate::term::Terminal;
use crate::util::{fmt_ms, one_line, truncate};
use crate::{cli_err, repl, CliError, Result};

/// Le point d'entrée : exécute la ligne de commande, rend le code de sortie du processus.
pub async fn run(cli: Cli, term: Arc<dyn Terminal>, out: Sink, err: Sink) -> Result<u8> {
    match cli.command {
        None => chat(cli.chat, term, out, err).await,
        Some(Command::Chat(args)) => chat(args, term, out, err).await,
        Some(Command::Sessions { action }) => sessions(action, term, out).await,
        Some(Command::Config { action }) => config(action, out),
        Some(Command::Plugins { action }) => crate::plugins::run(action, term, out).await,
        Some(Command::Studio { action }) => crate::studio::run(action, out).await,
        Some(Command::Backup {
            output,
            with_secrets,
            send,
            list,
            from,
        }) => {
            if send {
                crate::backup::send(&home_dir()?, &from, out).await
            } else if list {
                crate::backup::list(&home_dir()?, &from, out).await
            } else {
                crate::backup::backup(output, with_secrets, out).await
            }
        }
        Some(Command::Oracle { action }) => crate::oracle::run(action, term, out, err).await,
        Some(Command::Feed { action }) => crate::backup::feed(action, out).await,
        Some(Command::Restore {
            archive,
            remote,
            from,
            force,
            check,
        }) => {
            let remote = remote || from.from.is_some();
            crate::backup::restore_from(&home_dir()?, archive, remote, &from, force, check, out)
                .await
        }
        Some(Command::ImportHome {
            path,
            dry_run,
            sessions,
            profile,
        }) => {
            let code = crate::backup::import_home(path.clone(), dry_run, out.clone()).await?;
            if sessions {
                return crate::backup::import_sessions(
                    &path,
                    profile.as_deref(),
                    dry_run,
                    term,
                    out,
                )
                .await;
            }
            Ok(code)
        }
        Some(Command::Doctor {
            models,
            live,
            network,
            export,
        }) => {
            let home = home_dir()?;
            if network {
                return crate::models::network(&home, export.as_deref(), out).await;
            }
            let code = crate::models::doctor(&home, models, out.clone()).await?;
            if !live {
                return Ok(code);
            }
            Ok(code.max(crate::models::live(&home, term, out).await?))
        }
        Some(Command::Models { action }) => crate::models::run(&home_dir()?, action, out).await,
        Some(Command::Db {
            action: crate::args::DbAction::CopyToPostgres,
        }) => crate::backup::copy_to_postgres(out).await,
        Some(Command::Db {
            action: crate::args::DbAction::UseThisFolder,
        }) => crate::backup::use_this_folder(out).await,
        Some(Command::Db {
            action: crate::args::DbAction::AgentFolders,
        }) => crate::agent_folders::run(&home_dir()?, out).await,
        Some(Command::Acp(args)) => acp(args, term, out, err).await,
        Some(Command::Mcp {
            action: McpAction::Serve(args),
        }) => crate::mcp_serve::run(args, term, out).await,
        Some(Command::Eval {
            file,
            json,
            yolo,
            keep,
            only,
            models,
            against,
            repeat,
            max_cost,
            allow_commands,
            no_sandbox,
            jobs,
            allow_external,
            out_dir,
        }) => {
            let (engine, _) = Engine::open(&home_dir()?, term.clone()).await?;
            let engine = Arc::new(engine);
            let code = crate::eval::run(
                &file,
                crate::eval::EvalOpts {
                    json,
                    yolo,
                    keep,
                    only,
                    models,
                    against,
                    repeat,
                    max_cost,
                    allow_commands,
                    no_sandbox,
                    jobs,
                    allow_external,
                    out_dir,
                },
                engine.clone(),
                term,
                out,
            )
            .await;
            engine.shutdown().await;
            code
        }
        Some(Command::Computer { action }) => crate::computer::run(action, term, out).await,
        Some(Command::Commit(args)) => {
            let dir = std::env::current_dir().map_err(cli_err)?;
            crate::commit::run(args, &dir, term, out).await
        }
        Some(Command::Logout { address }) => crate::remote::logout(&address, &out),
        Some(Command::Completion { shell }) => {
            let mut script = Vec::new();
            let mut cli = <Cli as clap::CommandFactory>::command();
            clap_complete::generate(shell, &mut cli, "neo", &mut script);
            put(&out, &String::from_utf8_lossy(&script));
            Ok(0)
        }
        Some(Command::Agents { action }) => agents(&home_dir()?, action, out),
        Some(Command::ExportAgent { name, output }) => {
            crate::agent_file::export(&home_dir()?, &name, output, out)
        }
        Some(Command::ImportAgent {
            file,
            update,
            models,
        }) => crate::agent_file::import(&home_dir()?, &file, update, &models, out),
        Some(Command::CheckAgent { folder }) => crate::agent_file::check(&folder, out),
        Some(Command::Retention { json }) => crate::retention::show(&home_dir()?, json, out),
        Some(Command::PreviewAgent { file, json, diff }) => {
            crate::agent_file::preview(&home_dir()?, &file, json, diff, out)
        }
        Some(Command::Skills { action }) => skills(action, term, out).await,
        Some(Command::Update {
            check,
            tag,
            force,
            download_only,
            install_args,
        }) => crate::update::run(check, tag, force, download_only, install_args),
        Some(Command::Setup) => crate::setup::run(&home_dir()?, term, err).await,
        Some(Command::Version) => {
            let st = crate::ui::Style::stdout();
            put(
                &out,
                &format!("{} {}\n", st.accent("neo"), neo_server::VERSION),
            );
            Ok(0)
        }
    }
}

/// `neo acp` : le protocole d'éditeur sur stdin/stdout (stdout ne porte que du protocole).
async fn acp(args: AcpArgs, term: Arc<dyn Terminal>, out: Sink, err: Sink) -> Result<u8> {
    if let Some(AcpAction::Install {
        editor,
        print,
        file,
    }) = args.action
    {
        let launch = install::Launch {
            command: install::own_path()?,
            tools: args.tools,
            profile: args.profile,
            model: args.model,
            home: std::env::var("NEO_HOME").ok().filter(|h| !h.is_empty()),
        };
        let file = match file {
            Some(f) => f,
            None => {
                let home =
                    std::env::var_os("HOME").ok_or_else(|| CliError("HOME is not set".into()))?;
                let xdg = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from);
                install::settings_path(editor, home.as_ref(), xdg.as_deref())
            }
        };
        return install::run(editor, &file, &launch, print, &out);
    }
    let home = home_dir()?;
    if args.setup {
        return crate::setup::run(&home, term, err).await;
    }
    let config = Engine::load_config(&home)?;
    let client = crate::acp::Client::new(crate::render::stdout_sink(), crate::local::disk(&config));
    let editor = || Tools::Local(crate::local::tools(&config, client.clone()));
    let tools = match args.tools {
        AcpTools::Auto if config.tools.enabled => Tools::Daemon,
        AcpTools::Auto | AcpTools::Editor => editor(),
        AcpTools::Sandbox if config.tools.enabled => Tools::Daemon,
        AcpTools::Sandbox => return Err(crate::local::no_sandbox()),
        AcpTools::None => Tools::Off,
    };
    let engine = Arc::new(Engine::with_tools(config, &home, term.clone(), tools).await?);
    let opts = crate::acp::AcpOpts {
        profile: args.profile,
        model: args.model,
    };
    let stdin = tokio::io::BufReader::new(tokio::io::stdin());
    let code = crate::acp::serve(engine.clone(), term, stdin, client, err, opts).await;
    engine.shutdown().await;
    code
}

/// `neo agents` : les agents personnalisés et ce qui empêche d'en lire d'autres.
async fn skills(action: SkillsAction, term: Arc<dyn Terminal>, out: Sink) -> Result<u8> {
    use neo_extensions::skills::lifecycle::State;
    let home = home_dir()?;
    match action {
        SkillsAction::List => crate::skills::list(&home, &out).await,
        SkillsAction::Show { name } => crate::skills::show(&home, &name, &out).await,
        SkillsAction::Accept {
            name,
            version,
            reason,
        } => {
            let version = version.as_deref();
            crate::skills::decide(&home, &name, State::Active, version, &reason, &out).await
        }
        SkillsAction::Deprecate { name, reason } => {
            crate::skills::decide(&home, &name, State::Deprecated, None, &reason, &out).await
        }
        SkillsAction::Revoke { name, reason } => {
            crate::skills::decide(&home, &name, State::Revoked, None, &reason, &out).await
        }
        SkillsAction::Rollback { name } => crate::skills::rollback(&home, &name, &out).await,
        SkillsAction::Evaluate { name } => {
            let (engine, _) = Engine::open(&home, term).await?;
            let engine = Arc::new(engine);
            let code = crate::skills::evaluate(engine.clone(), &home, &name, &out).await;
            engine.shutdown().await;
            code
        }
    }
}

pub(crate) fn agents(
    home: &std::path::Path,
    action: Option<crate::args::AgentsAction>,
    out: Sink,
) -> Result<u8> {
    if let Some(crate::args::AgentsAction::New { name }) = action {
        let path = neo_server::subagents::agents::create(home, &name).map_err(CliError)?;
        put(&out, &format!("wrote {}\n", path.display()));
        return Ok(0);
    }
    let loaded = neo_server::subagents::agents::load(home);
    let dir = home.join(neo_server::subagents::agents::DIR);
    if loaded.agents.is_empty() && loaded.problems.is_empty() {
        put(
            &out,
            &format!("no agent defined (write {}/<name>.md)\n", dir.display()),
        );
        return Ok(0);
    }
    for a in &loaded.agents {
        let tools = a
            .toolsets
            .as_ref()
            .map_or_else(|| "all tools".to_owned(), |t| t.join(","));
        let model = a.model.as_deref().unwrap_or("default model");
        let rounds = a
            .max_rounds
            .map_or(String::new(), |r| format!(" · {r} rounds"));
        put(
            &out,
            &format!(
                "{:<20} {tools} · {model}{rounds}\n  {}\n",
                a.name, a.description
            ),
        );
    }
    for p in &loaded.problems {
        put(&out, &format!("skipped: {p}\n"));
    }
    Ok(if loaded.problems.is_empty() { 0 } else { 1 })
}

/// Code de sortie d'une requête arrêtée par un plafond (`--max-turns`, `--max-tokens`, `--max-budget-usd`).
pub const BUDGET_EXIT: u8 = 3;
/// Code de sortie d'un tour échoué sur une panne passagère (réseau, limite de débit, erreur du
/// fournisseur) : relancez avec `--resume <session> --retry`.
pub const RETRY_EXIT: u8 = 4;

/// Ce que `--retry` rejoue. On retrouve le dernier message de la personne puis ce qui a suivi :
/// - rien, ou seulement une réponse partielle (interrompue) : le tour est rejoué tel quel (texte vide :
///   `Chat::run_events` n'ajoute pas de message), après avoir retiré la réponse partielle ;
/// - des résultats d'outils : les outils ont DÉJÀ agi, on ne repart pas du début, on garde l'historique
///   et on invite le modèle à continuer ;
/// - une réponse finale : rien à rejouer.
const CONTINUE_PROMPT: &str = "Continue where you stopped.";
const RETRY_WINDOW: u32 = 200;

pub(crate) async fn retry_text(chat: &Chat) -> Result<String> {
    let store = &chat.engine.state.store;
    let id = &chat.session.id;
    let (rows, _) = store
        .last_messages(id, RETRY_WINDOW)
        .await
        .map_err(cli_err)?;
    let Some(at) = rows.iter().rposition(|m| m.role == neo_store::Role::User) else {
        return Err(CliError("nothing to retry: no message found".into()));
    };
    let tail = &rows[at + 1..];
    let finished = tail.last().is_some_and(|m| {
        m.role == neo_store::Role::Assistant && !m.interrupted && m.tool_calls_json.is_none()
    });
    if finished {
        return Err(CliError(
            "nothing to retry: the last turn of this session finished".into(),
        ));
    }
    if tail.iter().any(|m| m.role == neo_store::Role::Tool) {
        // Drop a trailing partial answer, keep the tool results.
        if let Some(m) = tail.last().filter(|m| {
            m.role == neo_store::Role::Assistant && m.interrupted && m.tool_calls_json.is_none()
        }) {
            store
                .truncate_from_rank(id, m.rank)
                .await
                .map_err(cli_err)?;
        }
        return Ok(CONTINUE_PROMPT.to_owned());
    }
    if let Some(first) = tail.first() {
        store
            .truncate_from_rank(id, first.rank)
            .await
            .map_err(cli_err)?;
    }
    Ok(String::new())
}

/// Couleurs seulement sur un terminal, et pas avec `NO_COLOR`.
fn color_wanted() -> bool {
    crate::ui::color_wanted()
}

pub fn chat_opts(args: &ChatArgs) -> ChatOpts {
    ChatOpts {
        profile: args.profile.clone(),
        model: args.model.clone(),
        cwd: args.cwd.clone(),
        folder: None,
        yolo: args.yolo,
        plan: args.plan,
        max_turns: args.max_turns,
        max_tokens: args.max_tokens,
        max_budget_usd: args.max_budget_usd,
        quiet: args.quiet,
        show_reasoning: args.show_reasoning,
        color: color_wanted(),
        markdown: crate::ui::answer_width(),
        output: if args.input_format == InputFormat::StreamJson {
            crate::json_out::OutputFormat::StreamJson
        } else {
            args.output_format
        },
    }
}

/// The message of `-q`, if there is one.
pub(crate) fn query(args: &ChatArgs) -> Result<Option<String>> {
    let query = match args.query.as_deref() {
        Some("-") => Some(read_stdin()?),
        Some(q) => Some(q.to_owned()),
        None => None,
    };
    match query {
        Some(q) if q.trim().is_empty() => Err(CliError("empty message".into())),
        q => Ok(q),
    }
}

async fn chat(args: ChatArgs, term: Arc<dyn Terminal>, out: Sink, err: Sink) -> Result<u8> {
    if let Some(server) = &args.server {
        if args.tools != ChatTools::Auto {
            return Err(CliError(
                "--tools does not go with --server: the tools are those of that server".into(),
            ));
        }
        return Box::pin(crate::remote::run(server, &args, term, out, err)).await;
    }
    let home = home_dir()?;
    // Premier lancement dans un terminal, en conversation : on propose la configuration guidée.
    if args.query.is_none()
        && !args.quiet
        && term.interactive()
        && !home.join(CONFIG_FILE).try_exists().map_err(cli_err)?
    {
        crate::setup::offer(&home, term.clone(), err.clone()).await?;
    }
    let first_launch = !home.join(CONFIG_FILE).try_exists().map_err(cli_err)?;
    let config = Engine::load_config(&home)?;
    let tools = match args.tools {
        ChatTools::Auto => Tools::Daemon,
        ChatTools::Sandbox if config.tools.enabled => Tools::Daemon,
        ChatTools::Sandbox => return Err(crate::local::no_sandbox()),
        ChatTools::Local => Tools::Local(crate::local::terminal(&config)),
        ChatTools::None => Tools::Off,
    };
    let engine = Engine::with_tools(config, &home, term.clone(), tools).await?;
    if first_launch && !args.quiet {
        put(
            &err,
            &format!(
                "neo: first launch, wrote default {CONFIG_FILE} in {}\n",
                home.display()
            ),
        );
    }
    let engine = Arc::new(engine);
    let code = run_chat(&args, engine.clone(), term, out, err).await;
    engine.shutdown().await;
    code
}

/// La conversation de `args` sur un moteur déjà ouvert (les tests l'appellent directement).
pub async fn run_chat(
    args: &ChatArgs,
    engine: Arc<Engine>,
    term: Arc<dyn Terminal>,
    out: Sink,
    err: Sink,
) -> Result<u8> {
    let mut opts = chat_opts(args);
    if engine.state.sessions.local_tools.is_some() {
        let folder = crate::local::folder(args.cwd.as_deref())?;
        opts.cwd = Some(folder.to_string_lossy().into_owned());
        opts.folder = Some(folder);
    }
    let query = query(args)?;
    if args.retry {
        if args.resume.is_none() && !args.continue_last {
            return Err(CliError("--retry needs --resume or --continue".into()));
        }
        if args.query.is_some() || args.input_format == InputFormat::StreamJson {
            return Err(CliError(
                "--retry replays the pending turn: give no message".into(),
            ));
        }
    }
    if args.input_format == InputFormat::StreamJson && args.query.is_some() {
        return Err(CliError(
            "--input-format stream-json replaces -q: send messages on stdin".into(),
        ));
    }
    let schema = parse_schema(args)?;
    let out_sink = out.clone();
    let mut chat = if let Some(spec) = &args.resume {
        let rec = engine.resolve_session(spec).await?;
        Chat::resume(engine.clone(), term, out, err.clone(), opts, rec)
    } else if args.continue_last {
        match engine.latest_session().await? {
            Some(rec) => Chat::resume(engine.clone(), term, out, err.clone(), opts, rec),
            None => return Err(CliError("no session to continue".into())),
        }
    } else {
        Chat::start(engine.clone(), term, out, err.clone(), opts).await?
    };
    if !chat.opts.quiet && query.is_some() {
        crate::local::warn(&chat);
    }
    if (args.resume.is_some() || args.continue_last) && !args.quiet {
        if let Some(runs) = engine.state.sessions.runs.get() {
            if let Some(line) = crate::turns::notice(runs, &chat.id().0).await {
                put(&err, &format!("{line}\n"));
            }
        }
    }
    let query = if args.retry {
        Some(retry_text(&chat).await?)
    } else {
        query
    };
    chat.listen();
    match query {
        Some(q) if chat.opts.output.is_json() => {
            let cancel = CancellationToken::new();
            let watcher = tokio::spawn(crate::chat::watch_ctrl_c(cancel.clone()));
            let code = run_json_turn(&mut chat, &q, schema.as_ref(), &out_sink, &err, cancel).await;
            watcher.abort();
            code
        }
        None if args.input_format == InputFormat::StreamJson => {
            let front = Arc::new(crate::stream_in::StreamFront::new(out_sink.clone()));
            engine.state.sessions.interaction.set_front(front.clone());
            let stdin = tokio::io::BufReader::new(tokio::io::stdin());
            crate::stream_in::run(&mut chat, schema.as_ref(), stdin, front, &err).await
        }
        Some(q) => {
            let end = chat.send(&q).await?;
            if !args.quiet {
                if let Some(l) = chat.stopped_by {
                    put(
                        &err,
                        &format!("neo: stopped by the {} budget\n", l.as_str()),
                    );
                }
                put(&err, &format!("session: {}\n", chat.session.id.0));
            }
            if matches!(end, TurnEnd::Failed(_)) && chat.retryable && !args.quiet {
                put(
                    &err,
                    &format!(
                        "neo: transient failure; retry with: neo --resume {} --retry\n",
                        chat.session.id.0
                    ),
                );
            }
            Ok(match (&end, chat.stopped_by) {
                (TurnEnd::Completed { .. }, Some(_)) => BUDGET_EXIT,
                (TurnEnd::Failed(_), _) if chat.retryable => RETRY_EXIT,
                _ => end.exit_code(),
            })
        }
        None => {
            repl::run(&mut chat).await?;
            Ok(0)
        }
    }
}

/// `--json-schema` : JSON en ligne ou `@fichier`, dans le sous-ensemble que sait valider le noyau.
fn parse_schema(args: &ChatArgs) -> Result<Option<serde_json::Value>> {
    let Some(raw) = args.json_schema.as_deref() else {
        return Ok(None);
    };
    let stream_in = args.input_format == InputFormat::StreamJson;
    if !stream_in && (!args.output_format.is_json() || args.query.is_none()) {
        return Err(CliError(
            "--json-schema needs -q and --output-format json|stream-json".into(),
        ));
    }
    let text = match raw.strip_prefix('@') {
        Some(path) => {
            std::fs::read_to_string(path).map_err(|e| CliError(format!("{path}: {e}")))?
        }
        None => raw.to_owned(),
    };
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| CliError(format!("--json-schema: {e}")))?;
    neo_server::subagents::structured::check_schema(&v)
        .map_err(|e| CliError(format!("--json-schema: {e}")))?;
    Ok(Some(v))
}

/// Le message suivi de la consigne de répondre en JSON conforme au schéma.
fn with_schema(q: &str, schema: &serde_json::Value) -> String {
    format!(
        "{q}\n\nReply with ONLY one JSON value that matches this JSON schema (no prose, no code fence):\n{schema}"
    )
}

/// Un tour en sortie JSON : lance le tour, écrit l'objet `result` sur `out` et rend le code de sortie.
/// Commun à `-q --output-format json` et à `--input-format stream-json` (un objet par message).
pub async fn run_json_turn(
    chat: &mut Chat,
    q: &str,
    schema: Option<&serde_json::Value>,
    out: &Sink,
    err: &Sink,
    cancel: CancellationToken,
) -> Result<u8> {
    let started = std::time::Instant::now();
    let prompt = match schema {
        Some(s) => with_schema(q, s),
        None => q.to_owned(),
    };
    let end = chat.turn(&prompt, cancel).await?;
    let got = chat.last.take().unwrap_or_default();
    let (subtype, structured) = match (&end, schema) {
        (TurnEnd::Completed { .. }, Some(s)) => {
            match neo_server::subagents::structured::resolve(s, &got.text) {
                Ok(v) => ("success", Some(v)),
                Err(why) => {
                    put(
                        err,
                        &format!("neo: reply does not match the schema: {why}\n"),
                    );
                    ("schema_mismatch", None)
                }
            }
        }
        (TurnEnd::Completed { .. }, None) => ("success", None),
        (TurnEnd::Interrupted, _) => ("interrupted", None),
        (TurnEnd::Failed(_), _) => ("error", None),
    };
    let limit = chat.stopped_by;
    let subtype = match (subtype, limit) {
        ("success", Some(_)) => "budget_exceeded",
        (other, _) => other,
    };
    let mut v = crate::json_out::result_json(
        &chat.session.id.0,
        subtype,
        &got,
        started.elapsed().as_millis(),
        structured,
    );
    if let Some(l) = limit {
        v["limit"] = serde_json::json!(l.as_str());
    }
    if subtype == "error" && chat.retryable {
        v["retryable"] = serde_json::json!(true);
    }
    if let Some((p, c)) = got.usage {
        v["usage"]["cached_tokens"] = serde_json::json!(got.cached);
        if let Some(price) = chat.price(&chat.session.model) {
            v["cost_usd"] = serde_json::json!(price.usd(p.into(), c.into(), got.cached.into()));
        }
    }
    crate::json_out::put_line(out, &v);
    Ok(match subtype {
        "schema_mismatch" => 1,
        "budget_exceeded" => BUDGET_EXIT,
        "error" if chat.retryable => RETRY_EXIT,
        _ => end.exit_code(),
    })
}

fn read_stdin() -> Result<String> {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s).map_err(cli_err)?;
    Ok(s)
}

fn config(action: ConfigAction, out: Sink) -> Result<u8> {
    use neo_store::config::Config;
    use neo_store::config_edit::{self, EditOp};
    let home = home_dir()?;
    let path = home.join(CONFIG_FILE);
    let edit_err = |e: config_edit::EditError| CliError(e.to_string());
    match action {
        ConfigAction::Path => put(&out, &format!("{}\n", path.display())),
        ConfigAction::Show => match std::fs::read_to_string(&path) {
            Ok(text) => put(&out, &crate::ui::yaml(crate::ui::Style::stdout(), &text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(CliError(format!(
                    "{} does not exist yet (any `neo` command creates it)",
                    path.display()
                )))
            }
            Err(e) => return Err(cli_err(e)),
        },
        ConfigAction::Get { key } => {
            let cfg = Config::load(&home).map_err(cli_err)?;
            let entries = config_edit::list_entries(&cfg, Some(&key)).map_err(edit_err)?;
            if entries.is_empty() {
                return Err(CliError(format!("`{key}` has no value")));
            }
            for (k, v) in entries {
                let v = config_edit::redact_value(&k, &v);
                // A leaf asked by its own key prints the bare value; a section prints `key = value`.
                if k == key {
                    put(&out, &format!("{}\n", show_value(&v)));
                } else {
                    put(&out, &format!("{k} = {}\n", show_value(&v)));
                }
            }
        }
        ConfigAction::Set { key, value } => {
            let v = parse_value(&value);
            // Before the first launch the data folder does not exist: get.sh sets a key right after installing.
            neo_store::create_private_dir_all(&home).map_err(cli_err)?;
            let r = config_edit::human_edit(&home, &key, &EditOp::Set(v)).map_err(edit_err)?;
            put(&out, &done_text(&key, &r, "set"));
        }
        ConfigAction::Unset { key } => {
            let r = config_edit::human_edit(&home, &key, &EditOp::Unset).map_err(edit_err)?;
            put(&out, &done_text(&key, &r, "unset"));
        }
        ConfigAction::Validate => {
            Config::load(&home).map_err(|e| CliError(format!("config.yaml is invalid: {e}")))?;
            put(&out, "config.yaml is valid\n");
        }
    }
    Ok(0)
}

/// `true`, `42`, `[a, b]`, `{k: v}` are read as JSON or YAML; anything else is a plain string.
fn parse_value(text: &str) -> serde_json::Value {
    let t = text.trim();
    if let Ok(v) = serde_json::from_str(t) {
        return v;
    }
    match serde_saphyr::from_str::<serde_json::Value>(t) {
        Ok(v) if !v.is_null() || t == "null" || t == "~" => v,
        _ => serde_json::Value::String(text.to_owned()),
    }
}

fn show_value(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn done_text(key: &str, r: &neo_store::config_edit::EditOutcome, verb: &str) -> String {
    if !r.wrote {
        return format!("{key}: unchanged\n");
    }
    let when = match neo_store::config_edit::reload_class(key) {
        neo_store::config_edit::Reload::Hot => "applied by a running server at once",
        neo_store::config_edit::Reload::Restart => "takes effect when the server restarts",
    };
    format!(
        "{key}: {verb} ({when}){}\n",
        if r.backup {
            "; the previous file is config.yaml.bak"
        } else {
            ""
        }
    )
}

async fn sessions(action: SessionsAction, term: Arc<dyn Terminal>, out: Sink) -> Result<u8> {
    let home = home_dir()?;
    match action {
        SessionsAction::Delete { session, yes } => {
            let (engine, _) = Engine::open(&home, term.clone()).await?;
            let rec = engine.resolve_session(&session).await?;
            if !yes {
                let q = format!(
                    "Delete session {} ({} messages)? [y/N] ",
                    rec.id.0,
                    engine
                        .store()
                        .messages_page(&rec.id, 1, 0, MessageOrder::Oldest)
                        .await
                        .map_or(0, |p| p.total)
                );
                match term.read_line(&q, false).await {
                    crate::term::Input::Line(l) if matches!(l.trim(), "y" | "Y" | "yes") => {}
                    _ => {
                        put(&out, "cancelled\n");
                        return Ok(1);
                    }
                }
            }
            let guard = engine
                .state
                .sessions
                .registry
                .begin_delete(&rec.id.0)
                .map_err(|_| CliError("session busy".into()))?;
            let had_tools = serde_json::from_str::<Vec<String>>(&rec.tools_json)
                .map_or(true, |v| !v.is_empty());
            engine
                .store()
                .delete_session(&rec.id)
                .await
                .map_err(cli_err)?;
            guard.commit();
            engine.state.sessions.agent.forget_session(&rec.id.0);
            engine
                .state
                .sessions
                .drop_deleted_workspace(&rec.id.0, had_tools)
                .await;
            engine.shutdown().await;
            put(&out, &format!("deleted {}\n", rec.id.0));
            Ok(0)
        }
        SessionsAction::Runs { session } => {
            let (store, runs) = journal(&home)?;
            let rec = find(&store, &session).await?;
            crate::turns::list(&runs, &rec, &out).await
        }
        SessionsAction::Reconcile {
            session,
            step,
            done,
            not_done: _,
            note,
        } => {
            let (store, runs) = journal(&home)?;
            let rec = find(&store, &session).await?;
            crate::turns::reconcile(&runs, &rec, step, done, note, &out).await
        }
        SessionsAction::Workflows { session } => {
            let (store, runs) = journal(&home)?;
            let rec = find(&store, &session).await?;
            crate::turns::workflows(&store, &runs, &rec, &out).await
        }
        SessionsAction::Abandon { session } => {
            let (store, runs) = journal(&home)?;
            let rec = find(&store, &session).await?;
            crate::turns::abandon(&runs, &rec, &out).await
        }
        SessionsAction::Resume { session, workflow } => {
            let (engine, _) = Engine::open(&home, term.clone()).await?;
            let engine = Arc::new(engine);
            let rec = engine.resolve_session(&session).await?;
            let opts = chat_opts(&ChatArgs::default());
            let err = crate::render::stderr_sink();
            let code = match &workflow {
                Some(run) => {
                    crate::turns::resume_workflow(engine.clone(), term, out, err, opts, rec, run)
                        .await
                }
                None => crate::turns::resume(engine.clone(), term, out, err, opts, rec).await,
            };
            engine.shutdown().await;
            code
        }
        action @ SessionsAction::Trace { .. } => {
            let (store, runs) = journal(&home)?;
            // What a terminal that is gone left open.
            neo_server::tracing::settle(&store, &runs.owners(), None, false).await;
            sessions_store(action, &store, out).await
        }
        other => {
            // Lecture et renommage : la base suffit, pas besoin des démons.
            let (config, _) = neo_store::config::Config::load(&home)
                .map(|c| (c, ()))
                .map_err(cli_err)?;
            let store = Store::open(&config.data_dir.join(neo_server::DB_FILE)).map_err(cli_err)?;
            sessions_store(other, &store, out).await
        }
    }
}

async fn find(store: &Store, spec: &str) -> Result<neo_store::SessionRecord> {
    let spec = spec.trim();
    if let Ok(rec) = store.get_session(&SessionId(spec.to_owned())).await {
        return Ok(rec);
    }
    let page = store
        .session_page(SessionQuery {
            limit: 200,
            offset: 0,
            min_messages: 0,
            archived: ArchivedFilter::Include,
            order: SessionOrder::Recent,
        })
        .await
        .map_err(cli_err)?;
    let hits: Vec<_> = page
        .rows
        .iter()
        .filter(|s| !spec.is_empty() && s.id.0.starts_with(spec))
        .collect();
    match hits.as_slice() {
        [] => Err(CliError(format!("no session matches {spec:?}"))),
        [one] => store.get_session(&one.id).await.map_err(cli_err),
        many => Err(CliError(format!(
            "{} sessions start with {spec:?}; give more characters",
            many.len()
        ))),
    }
}

/// The database and the journal of its turns, without the daemons.
fn journal(home: &std::path::Path) -> Result<(Store, Arc<neo_server::runs::Runs>)> {
    let config = neo_store::config::Config::load(home).map_err(cli_err)?;
    let store = Store::open_configured(&config, home, neo_server::DB_FILE).map_err(cli_err)?;
    let runs = crate::turns::journal(&store, &config.data_dir);
    Ok((store, runs))
}

/// `neo sessions trace`: the traces of a session, or one of them as a tree.
async fn trace_of(
    store: &Store,
    session: &str,
    trace: Option<&str>,
    otlp: bool,
    out: Sink,
) -> Result<u8> {
    let rec = find(store, session).await?;
    let traces = traces(store, &rec.id, 200).await.map_err(cli_err)?;
    let st = crate::ui::Style::stdout();
    let Some(wanted) = trace else {
        if otlp {
            return Err(CliError(
                "--otlp needs a trace, or --timeline and the id of a piece of work".into(),
            ));
        }
        if traces.is_empty() {
            put(&out, &format!("{}\n", st.dim("no trace")));
        }
        for w in &traces {
            let t = &w.sum;
            put(
                &out,
                &format!(
                    "{}  {}  {:>3} spans  {}  {}{}\n",
                    t.trace_id,
                    st.dim(&fmt_ms(t.start_us / 1000)),
                    t.spans,
                    t.duration_us
                        .map_or_else(|| "-".into(), |d| format!("{:.1}s", d as f64 / 1e6)),
                    t.status.as_deref().unwrap_or("running"),
                    st.dim(&why_started(w.cause.as_deref(), w.origin.as_deref())),
                ),
            );
        }
        return Ok(0);
    };
    let hits: Vec<_> = traces
        .iter()
        .map(|t| &t.sum)
        .filter(|t| t.trace_id.starts_with(wanted))
        .collect();
    let [one] = hits.as_slice() else {
        return Err(CliError(format!(
            "{} traces start with {wanted:?}",
            hits.len()
        )));
    };
    let spans = store
        .trace_get(&rec.id, &one.trace_id)
        .await
        .map_err(cli_err)?;
    if otlp {
        let doc = neo_server::telemetry::document_of_rows("neo", &spans);
        put(&out, &format!("{doc}\n"));
        return Ok(0);
    }
    // What was at work when the process stopped has no span: its segment says so.
    let rows = store
        .segments_of_trace(&rec.id, &one.trace_id)
        .await
        .map_err(cli_err)?;
    for s in rows.iter().filter(|s| s.kind != "job") {
        if !spans.iter().any(|p| p.span_id == s.span_id) {
            let line = match s.status.as_str() {
                "running" => "still at work",
                "interrupted" => "cut short: neo stopped, its end was not recorded",
                _ => "its span is not recorded",
            };
            put(
                &out,
                &format!(
                    "{} {}  {}\n",
                    s.kind.replace('_', " "),
                    s.work_id,
                    st.dim(line)
                ),
            );
        }
    }
    for (depth, s) in trace_tree(&spans) {
        let status = if s.status == "ok" {
            String::new()
        } else {
            format!("  {}", s.status)
        };
        put(
            &out,
            &format!(
                "{}{}  {}{status}\n",
                "  ".repeat(depth),
                s.name,
                st.dim(&format!("{:.2}s", s.duration_us as f64 / 1e6)),
            ),
        );
    }
    Ok(0)
}

/// Why a trace started, when it was not a message, and what it goes on with.
fn why_started(cause: Option<&str>, origin: Option<&str>) -> String {
    let cause = match cause {
        None | Some("message") => String::new(),
        Some(c) => format!("  {}", c.replace('_', " ")),
    };
    match origin {
        Some(o @ ("missing" | "expired")) => format!("{cause}  (earlier trace {o})"),
        _ => cause,
    }
}

/// `neo sessions trace --timeline`: every piece of a work, in order, with the restarts between them.
async fn timeline_of(store: &Store, session: &str, id: &str, otlp: bool, out: Sink) -> Result<u8> {
    let rec = find(store, session).await?;
    // A trace may be given by its first characters.
    let id = traces(store, &rec.id, 200)
        .await
        .map_err(cli_err)?
        .into_iter()
        .map(|t| t.sum.trace_id)
        .find(|t| id.len() >= 4 && t.starts_with(id))
        .unwrap_or_else(|| id.to_owned());
    let Some(line) = neo_server::trace_timeline::read(store, &rec.id, &id)
        .await
        .map_err(cli_err)?
    else {
        return Err(CliError(format!(
            "nothing is recorded of {id} in this session"
        )));
    };
    if otlp {
        let mut spans = Vec::new();
        for p in line.segments.iter().filter(|p| !p.nested) {
            spans.extend(
                store
                    .trace_get(&rec.id, &p.trace_id)
                    .await
                    .map_err(cli_err)?,
            );
        }
        let doc = neo_server::telemetry::document_of_rows("neo", &spans);
        put(&out, &format!("{doc}\n"));
        return Ok(0);
    }
    let st = crate::ui::Style::stdout();
    // Once a trace: its other pieces ran in the same process.
    let mut told = std::collections::HashSet::new();
    for p in &line.segments {
        if let Some(b) = p.before.as_ref().filter(|b| b.state != "linked") {
            put(
                &out,
                &format!("-- the earlier trace is {}: not shown --\n", b.state),
            );
        } else if p.after_restart && told.insert(&p.trace_id) {
            put(&out, "-- neo restarted --\n");
        }
        let took = match (p.duration_us, p.status.as_str()) {
            (Some(d), _) => format!("{:.1}s", d as f64 / 1e6),
            (None, "running") => "at work".to_owned(),
            (None, _) => "end unknown".to_owned(),
        };
        let lost = match p.recorded.as_str() {
            "partial" => "  some spans are lost",
            "none" => "  no span is kept",
            _ => "",
        };
        put(
            &out,
            &format!(
                "{}{}  {} {}  {}  {}  {took}{}\n",
                if p.nested { "  " } else { "" },
                st.dim(&fmt_ms(p.start_us / 1000)),
                p.kind.replace('_', " "),
                p.work_id
                    .get(..12)
                    .filter(|_| p.kind == "turn")
                    .unwrap_or(&p.work_id),
                p.cause.replace('_', " "),
                p.status,
                st.dim(&format!(
                    "{lost}  trace {}",
                    p.trace_id.get(..8).unwrap_or(&p.trace_id)
                )),
            ),
        );
    }
    Ok(0)
}

/// The spans in tree order with their depth. A span whose parent was not recorded is a root.
fn trace_tree(spans: &[neo_store::SpanRow]) -> Vec<(usize, &neo_store::SpanRow)> {
    let known: std::collections::HashSet<&str> = spans.iter().map(|s| s.span_id.as_str()).collect();
    let parent = |s: &neo_store::SpanRow| {
        s.parent_id
            .clone()
            .filter(|p| known.contains(p.as_str()))
            .unwrap_or_default()
    };
    let mut children: std::collections::HashMap<String, Vec<&neo_store::SpanRow>> =
        Default::default();
    for s in spans {
        children.entry(parent(s)).or_default().push(s);
    }
    let mut out = Vec::new();
    let mut stack: Vec<(usize, &neo_store::SpanRow)> = children
        .get("")
        .into_iter()
        .flatten()
        .rev()
        .map(|s| (0, *s))
        .collect();
    while let Some((depth, s)) = stack.pop() {
        // Each span once, whatever its ids say.
        if out.len() >= spans.len() {
            break;
        }
        out.push((depth, s));
        for c in children.get(&s.span_id).into_iter().flatten().rev() {
            stack.push((depth + 1, *c));
        }
    }
    out
}

pub async fn sessions_store(action: SessionsAction, store: &Store, out: Sink) -> Result<u8> {
    match action {
        SessionsAction::Trace {
            session,
            trace,
            otlp,
            timeline: None,
        } => trace_of(store, &session, trace.as_deref(), otlp, out).await,
        SessionsAction::Trace {
            session,
            otlp,
            timeline: Some(id),
            ..
        } => timeline_of(store, &session, &id, otlp, out).await,
        SessionsAction::List { limit, all } => {
            let page = store
                .session_page_filtered(
                    SessionQuery {
                        limit: limit.clamp(1, 200),
                        offset: 0,
                        min_messages: 1,
                        archived: if all {
                            ArchivedFilter::Include
                        } else {
                            ArchivedFilter::Exclude
                        },
                        order: SessionOrder::Recent,
                    },
                    &SourceFilter {
                        include: Vec::new(),
                        exclude: crate::engine::background_sources(),
                        owner: None,
                    },
                )
                .await
                .map_err(cli_err)?;
            let st = crate::ui::Style::stdout();
            if page.rows.is_empty() {
                put(&out, &format!("{}\n", st.dim("no sessions")));
            }
            for s in &page.rows {
                let title = s
                    .title
                    .clone()
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| truncate(&one_line(&s.preview), 50));
                put(
                    &out,
                    &format!(
                        "{}  {}  {}  {}\n",
                        st.dim(&s.id.0),
                        st.dim(&fmt_ms(s.updated_at)),
                        st.dim(&format!("{:>4} msg", s.message_count)),
                        title
                    ),
                );
            }
            Ok(0)
        }
        SessionsAction::Show { session, limit } => {
            let rec = find(store, &session).await?;
            let st = crate::ui::Style::stdout();
            put(
                &out,
                &format!(
                    "{} {}  {} {}  {} {}  {} {}\n",
                    st.dim("session"),
                    st.accent(&rec.id.0),
                    st.dim("model"),
                    rec.model,
                    st.dim("profile"),
                    crate::talk::shown(&rec.profile),
                    st.dim("created"),
                    fmt_ms(rec.created_at)
                ),
            );
            if let Some(t) = &rec.title {
                put(&out, &format!("{} {}\n", st.dim("title:"), st.bold(t)));
            }
            let page = store
                .messages_page(&rec.id, limit.clamp(1, 500), 0, MessageOrder::Latest)
                .await
                .map_err(cli_err)?;
            for m in page.rows.iter().filter(|m| m.display_kind.is_none()) {
                let who = match m.role {
                    Role::User => st.accent("you>"),
                    Role::Assistant => st.hot("neo>"),
                    Role::Tool => st.dim("tool>"),
                    Role::System => continue,
                };
                let body = if m.role == Role::Assistant && m.content.trim().is_empty() {
                    "[tool calls]".to_owned()
                } else {
                    m.content.clone()
                };
                put(&out, &format!("\n{who} {}\n", truncate(body.trim(), 4000)));
            }
            Ok(0)
        }
        SessionsAction::Rename { session, title } => {
            let rec = find(store, &session).await?;
            let title = title.join(" ");
            store
                .update_session_flags(
                    &rec.id,
                    SessionPatch {
                        title: Some(Some(title.clone())),
                        ..SessionPatch::default()
                    },
                )
                .await
                .map_err(cli_err)?;
            put(&out, &format!("{}  {title}\n", rec.id.0));
            Ok(0)
        }
        SessionsAction::Delete { .. }
        | SessionsAction::Runs { .. }
        | SessionsAction::Reconcile { .. }
        | SessionsAction::Resume { .. }
        | SessionsAction::Abandon { .. }
        | SessionsAction::Workflows { .. } => {
            Err(CliError("internal: this command is handled above".into()))
        }
    }
}
