//! La ligne de commande. Noms et options calqués sur le `neo` de hermes-agent
//! (`chat -q/-m/-r/-c`, `sessions list`…), pour que les outils qui l'appellent marchent.

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::json_out::{InputFormat, OutputFormat};

#[derive(Debug, Parser)]
#[command(
    name = "neo",
    version = neo_server::VERSION,
    about = "Chat in the terminal with the Neo agent (same core as neo-server, no server)"
)]
pub struct Cli {
    #[command(flatten)]
    pub chat: ChatArgs,
    #[command(subcommand)]
    pub command: Option<Command>,
}

impl Cli {
    /// Les options du chat valent des deux côtés de `chat` (`neo -p work chat -q hi` comme
    /// `neo chat -p work -q hi`) ; devant une autre commande elles n'auraient aucun effet, on le dit.
    pub fn normalize(mut self) -> std::result::Result<Cli, String> {
        if self.chat == ChatArgs::default() {
            return Ok(self);
        }
        match self.command.take() {
            None => {}
            Some(Command::Chat(own)) => {
                let merged = own.over(std::mem::take(&mut self.chat));
                if merged.resume.is_some() && merged.continue_last {
                    return Err("--resume and --continue cannot be used together".into());
                }
                self.command = Some(Command::Chat(merged));
            }
            Some(_) => {
                return Err(
                    "chat options (-q, -m, -p, -r, -c…) only apply to a chat: put the options of a command after its name"
                        .into(),
                )
            }
        }
        Ok(self)
    }
}

/// Un message tapé sans `-q` (`neo "bonjour"`) ressemble à une commande inconnue : dire comment l'envoyer.
pub fn message_hint(e: &clap::Error) -> Option<String> {
    use clap::error::{ContextKind, ContextValue, ErrorKind};
    let kind = match e.kind() {
        ErrorKind::InvalidSubcommand => ContextKind::InvalidSubcommand,
        ErrorKind::UnknownArgument => ContextKind::InvalidArg,
        _ => return None,
    };
    // Une commande mal tapée a déjà sa suggestion.
    if e.get(ContextKind::SuggestedSubcommand).is_some()
        || e.get(ContextKind::SuggestedArg).is_some()
    {
        return None;
    }
    match e.get(kind) {
        Some(ContextValue::String(s)) if !s.starts_with('-') => Some(format!(
            "to send a message: neo -q {s:?}   (or run `neo` alone to chat)"
        )),
        _ => None,
    }
}

/// Options du chat, valables sur `neo` seul et sur `neo chat`.
#[derive(Debug, Clone, Default, PartialEq, Args)]
pub struct ChatArgs {
    /// One message, then exit (`-` reads it from stdin). The answer goes to stdout.
    #[arg(short = 'q', long = "query", value_name = "MESSAGE")]
    pub query: Option<String>,
    /// Talk to a neo that runs elsewhere (`https://neo.<tailnet>.ts.net`): the conversation, the model and
    /// the tools stay on that server.
    #[arg(long, value_name = "ADDRESS")]
    pub server: Option<String>,
    /// Model, a name declared in config.yaml (default: `default_model`).
    #[arg(short = 'm', long)]
    pub model: Option<String>,
    /// Profile of the new session.
    #[arg(short = 'p', long)]
    pub profile: Option<String>,
    /// Where files are read and commands run. `local`: the current folder (or `--cwd`), on this machine, as you,
    /// without isolation; each change and each command is asked first.
    #[arg(long, value_enum, default_value_t)]
    pub tools: ChatTools,
    /// Resume a session (its id, or the first characters of it).
    #[arg(
        short = 'r',
        long,
        value_name = "SESSION",
        conflicts_with = "continue_last"
    )]
    pub resume: Option<String>,
    /// Resume the most recent session.
    #[arg(short = 'c', long = "continue")]
    pub continue_last: bool,
    /// With `--resume` or `--continue`: run again the turn that failed (or was cut short) instead of
    /// sending a new message. A transient failure (network, rate limit, server error) exits with 4.
    #[arg(long)]
    pub retry: bool,
    /// Run commands without asking (the hard floor of the approval policy still applies).
    #[arg(long)]
    pub yolo: bool,
    /// Start in plan mode: read-only tools until you approve the plan the agent submits.
    #[arg(long)]
    pub plan: bool,
    /// Stop the tool rounds of a turn after N rounds (never above `tools.max_rounds`); the model then
    /// answers in plain text.
    #[arg(long, value_name = "N")]
    pub max_turns: Option<usize>,
    /// Same, once a turn has spent N tokens (prompt + completion, all its model calls).
    #[arg(long, value_name = "N")]
    pub max_tokens: Option<u64>,
    /// Same, once a turn has spent this many dollars (needs `price_input`/`price_output` on the model).
    #[arg(long, value_name = "USD")]
    pub max_budget_usd: Option<f64>,
    /// Only the answer on stdout; no tool lines, notes or banner.
    #[arg(short = 'Q', long)]
    pub quiet: bool,
    /// Show the model's reasoning, when it streams it.
    #[arg(long)]
    pub show_reasoning: bool,
    /// With `-q`: `text` (default), `json` (one final object) or `stream-json` (one JSON line per event).
    #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
    pub output_format: OutputFormat,
    /// `stream-json`: read messages from stdin, one JSON object per line (`{"type":"user","text":"…"}`,
    /// `approval_response`, `clarify_response`, `interrupt`); answers go out as `stream-json` lines.
    #[arg(long, value_enum, default_value_t = InputFormat::Text)]
    pub input_format: InputFormat,
    /// With `-q`: the reply must be JSON matching this schema (inline JSON, or `@file`); it is validated
    /// and returned as `structured_output` (needs `--output-format json|stream-json`).
    #[arg(long, value_name = "SCHEMA")]
    pub json_schema: Option<String>,
    /// Working folder of the new session (a declared host root, or a plain label; with `--tools local`, the folder
    /// to work in).
    #[arg(long)]
    pub cwd: Option<String>,
}

impl ChatArgs {
    /// Ces options, complétées par celles de `base` (données avant `chat`).
    fn over(self, base: ChatArgs) -> ChatArgs {
        ChatArgs {
            query: self.query.or(base.query),
            server: self.server.or(base.server),
            model: self.model.or(base.model),
            profile: self.profile.or(base.profile),
            tools: if self.tools == ChatTools::default() {
                base.tools
            } else {
                self.tools
            },
            resume: self.resume.or(base.resume),
            continue_last: self.continue_last || base.continue_last,
            retry: self.retry || base.retry,
            yolo: self.yolo || base.yolo,
            plan: self.plan || base.plan,
            max_turns: self.max_turns.or(base.max_turns),
            max_tokens: self.max_tokens.or(base.max_tokens),
            max_budget_usd: self.max_budget_usd.or(base.max_budget_usd),
            quiet: self.quiet || base.quiet,
            show_reasoning: self.show_reasoning || base.show_reasoning,
            output_format: if self.output_format == OutputFormat::default() {
                base.output_format
            } else {
                self.output_format
            },
            input_format: if self.input_format == InputFormat::default() {
                base.input_format
            } else {
                self.input_format
            },
            json_schema: self.json_schema.or(base.json_schema),
            cwd: self.cwd.or(base.cwd),
        }
    }
}

/// The storage of the full backups, when config.yaml is lost or to name another one.
#[derive(Debug, Clone, Default, PartialEq, Eq, clap::Args)]
pub struct StorageArgs {
    /// s3://bucket[/prefix], azure://account/container[/prefix], gs://bucket[/prefix] or a folder.
    #[arg(long, value_name = "URL")]
    pub from: Option<String>,
    /// Variable that holds the encryption key (default: backup.full.key_env, or NEO_BACKUP_KEY).
    #[arg(long, value_name = "NAME")]
    pub key_env: Option<String>,
    /// Address of an S3-compatible storage.
    #[arg(long, value_name = "URL")]
    pub endpoint: Option<String>,
    /// Region of an S3 storage.
    #[arg(long)]
    pub region: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Chat (the default): interactive, or one message with `-q`.
    Chat(ChatArgs),
    /// List, show, rename or delete stored sessions.
    Sessions {
        #[command(subcommand)]
        action: SessionsAction,
    },
    /// Where the configuration lives, and what it says.
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// The skills the agent writes: their state, and accept, roll back or withdraw them.
    Skills {
        #[command(subcommand)]
        action: SkillsAction,
    },
    /// Manage plugins: list, inspect, enable, disable, validate.
    Plugins {
        #[command(subcommand)]
        action: Option<PluginsAction>,
    },
    /// The Studio's editors (embedded in the WebUI): install draw.io, see what is installed.
    Studio {
        #[command(subcommand)]
        action: StudioAction,
    },
    /// The notification feed ("Aujourd'hui" > Journal): post a line from a script.
    Feed {
        #[command(subcommand)]
        action: FeedAction,
    },
    /// Oracle, the single assistant that drives Neo: talk to it, follow and close its work, its notes, its settings.
    Oracle {
        #[command(subcommand)]
        action: Option<OracleAction>,
    },
    /// Save the data folder in a .tar.gz (database copied consistently; secrets only with --with-secrets).
    Backup {
        /// The archive to write (default: neo-backup-<date>.tar.gz here). Never overwritten.
        #[arg(short = 'o', long)]
        output: Option<String>,
        /// Include .env, vault.enc, mcp-tokens and hooks.key (the archive is then as sensitive as the vault).
        #[arg(long)]
        with_secrets: bool,
        /// Make the scheduled full backup now: encrypted and sent to `backup.full.to`.
        #[arg(long, conflicts_with_all = ["output", "with_secrets", "list"])]
        send: bool,
        /// List the copies on the storage.
        #[arg(long, conflicts_with_all = ["output", "with_secrets"])]
        list: bool,
        #[command(flatten)]
        from: StorageArgs,
    },
    /// Restore a backup into the data folder (empty, or put aside with --force).
    Restore {
        /// The file written by `neo backup`; with --remote or --from, the name of a copy of the storage, or `latest`.
        archive: String,
        /// Take the copy from the storage (`backup.full.to`, or --from).
        #[arg(long)]
        remote: bool,
        #[command(flatten)]
        from: StorageArgs,
        /// Put what is in the data folder aside first.
        #[arg(long)]
        force: bool,
        /// Only say whether the archive can be restored: tried in a temporary folder, the data folder is not touched.
        #[arg(long, conflicts_with = "force")]
        check: bool,
    },
    /// Take the skills and the memory of a hermes-agent folder (`~/.hermes`); scanned, never overwriting.
    ImportHome {
        /// The hermes-agent data folder.
        path: String,
        /// Say what would be taken, write nothing.
        #[arg(long)]
        dry_run: bool,
        /// Also take the conversations of its state.db (title, folder, dates, active messages; the
        /// model, system prompt and tools are those of the profile here).
        #[arg(long)]
        sessions: bool,
        /// Profile that receives the conversations (default: the root profile).
        #[arg(short = 'p', long)]
        profile: Option<String>,
    },
    /// Speak the Agent Client Protocol on stdin/stdout, so an editor (Zed, JetBrains…) can use Neo as its agent.
    Acp(AcpArgs),
    /// Let another agent (Claude Code, Cursor, VS Code…) read this neo over the Model Context Protocol.
    Mcp {
        #[command(subcommand)]
        action: McpAction,
    },
    /// Lend the screen, the mouse and the keyboard of this computer to your conversations.
    Computer {
        #[command(subcommand)]
        action: ComputerAction,
    },
    /// Custom agents of `<data folder>/agents/*.md` (what `delegate_task` can name): list them, or write a new one.
    Agents {
        #[command(subcommand)]
        action: Option<AgentsAction>,
    },
    /// Write one agent to an archive, without its memory, conversations or secrets (as the editor's Export).
    ExportAgent {
        /// The agent's name.
        name: String,
        /// The archive to write (default: <name>.neo-agent.tar here). Never overwritten.
        #[arg(long)]
        output: Option<std::path::PathBuf>,
    },
    /// Say what an agent archive holds and would change here, and what is missing. Writes nothing; exits 2 when
    /// something is missing.
    PreviewAgent {
        /// A file written by `neo export-agent`.
        file: std::path::PathBuf,
        /// Print the preview as one JSON object.
        #[arg(long)]
        json: bool,
        /// Also show the lines that would change in the files already here.
        #[arg(long)]
        diff: bool,
    },
    /// Check an agent kept as a folder (an unpacked export), without a server: layout, secrets, YAML. Exits 1 when
    /// it is refused. For the pipeline of a Git repository.
    CheckAgent {
        /// The folder of the agent.
        folder: std::path::PathBuf,
    },
    /// Show what this server keeps and for how long, and who is under a hold. Read from `config.yaml`.
    Retention {
        /// Print one JSON object.
        #[arg(long)]
        json: bool,
    },
    /// Create a NEW agent from an archive: persona, description, test cases and sub-agents. Its rights, skills
    /// and assets are left out, and said. An agent of that name is only touched with `--update`.
    ImportAgent {
        /// Replace the persona, description, test cases and sub-agents of the agent of that name.
        #[arg(long)]
        update: bool,
        /// Use another model of this server where the file names one: `--model old=new` (repeatable).
        #[arg(long = "model", value_name = "OLD=NEW")]
        models: Vec<String>,
        /// A file written by `neo export-agent`.
        file: std::path::PathBuf,
    },
    /// Write the message of a Git commit from the staged changes, show it, and commit once you accept it.
    Commit(CommitArgs),
    /// Forget the sign-in kept for a neo that runs elsewhere (`neo --server`, behind a single sign-on).
    Logout {
        /// The address given to `--server`.
        address: String,
    },
    /// Print the completion script of a shell (`source <(neo completion bash)`).
    Completion { shell: clap_complete::Shell },
    /// Run the test cases of a YAML file (message, then checks on the reply and the tools called), each in a fresh session.
    Eval {
        /// The YAML file of cases.
        file: String,
        /// Print one JSON object instead of the PASS/FAIL lines.
        #[arg(long)]
        json: bool,
        /// Let the agent run commands without asking (otherwise an approval is refused).
        #[arg(long)]
        yolo: bool,
        /// Keep the sessions of the cases (they are deleted by default).
        #[arg(long)]
        keep: bool,
        /// Only the cases whose name contains this text.
        #[arg(long, value_name = "TEXT")]
        only: Option<String>,
        /// The model to test; several, separated by commas, are compared: cases passed, time, cost.
        #[arg(short = 'm', long, value_delimiter = ',', value_name = "MODELS")]
        models: Vec<String>,
        /// Compare with an earlier run, saved with --json: tokens, cache, cost, cases passed.
        #[arg(long, value_name = "FILE")]
        against: Option<String>,
        /// Run each case this many times, to see what varies (1 to 20). A case that passes only sometimes fails.
        #[arg(long, value_name = "N", default_value_t = 1)]
        repeat: u32,
        /// Stop once this many US dollars are spent: the cases left are not run, and the run fails.
        #[arg(long, value_name = "USD")]
        max_cost: Option<f64>,
        /// Benchmark: run up to this many at once (1 to 8). Durations then include the wait on each other.
        #[arg(long, value_name = "N", default_value_t = 1)]
        jobs: u32,
        /// Benchmark: let the agent and the validators run commands on this machine. They are kept to
        /// the case's folder, without network (Linux).
        #[arg(long)]
        allow_commands: bool,
        /// Benchmark: run those commands as you, with your files and network, instead of isolated.
        #[arg(long, requires = "allow_commands")]
        no_sandbox: bool,
        /// Benchmark: also run the cases marked `external`, on your real setup and data.
        #[arg(long)]
        allow_external: bool,
        /// Benchmark: write results.json and summary.md into this folder.
        #[arg(long = "out", value_name = "DIR")]
        out_dir: Option<String>,
    },
    /// Read-only checks: data folder, config.yaml, database and its index, default model key.
    Doctor {
        /// Also ask each provider for its model list: does it still have every declared model? (No model is called.)
        #[arg(long)]
        models: bool,
        /// Also use your accounts for real: every model answers one short question (it costs a little), GitHub, GitLab,
        /// calendars and mailbox are read, the voice speaks and listens. Nothing is written anywhere.
        #[arg(long)]
        live: bool,
        /// Check only the network: every host neo needs with this configuration, reached (name, connection,
        /// certificate) from the part that connects. Nothing is sent beyond the TLS handshake.
        #[arg(long, conflicts_with_all = ["models", "live"])]
        network: bool,
        /// With --network: write the list of hosts and do not connect, for the network team.
        #[arg(long, value_name = "FORMAT", requires = "network", value_parser = ["table", "json"],
              num_args = 0..=1, default_missing_value = "table")]
        export: Option<String>,
    },
    /// The declared models: context, price per million tokens, effort levels.
    Models {
        #[command(subcommand)]
        action: Option<ModelsAction>,
    },
    /// Database operations (moving to PostgreSQL for high availability).
    Db {
        #[command(subcommand)]
        action: DbAction,
    },
    /// Guided, step-by-step setup: provider, API key, default model.
    Setup,
    /// Check for, download and install the latest release (GitHub; runs deploy/get.sh).
    Update {
        /// Only say whether a newer version exists.
        #[arg(long)]
        check: bool,
        /// Install this release (vX.Y.Z) instead of the latest.
        #[arg(long)]
        tag: Option<String>,
        /// Reinstall even if this is already the latest version.
        #[arg(long)]
        force: bool,
        /// Download, verify and unpack only (Linux: then `sudo ./install.sh update`).
        #[arg(long)]
        download_only: bool,
        /// Arguments passed to install.sh (Linux), after `--`.
        #[arg(last = true)]
        install_args: Vec<String>,
    },
    /// Print the version.
    Version,
}

#[derive(Debug, Default, Args)]
pub struct CommitArgs {
    /// What the diff does not say: the reason, a ticket number, the language to write in.
    pub hint: Vec<String>,
    /// Commit every change of the files Git already follows (`git commit -a`).
    #[arg(short = 'a', long)]
    pub all: bool,
    /// Commit without asking.
    #[arg(short = 'y', long, conflicts_with = "print")]
    pub yes: bool,
    /// Print the message on stdout and commit nothing.
    #[arg(long)]
    pub print: bool,
    /// Model, a name declared in config.yaml (default: the one of the profile).
    #[arg(short = 'm', long, conflicts_with = "server")]
    pub model: Option<String>,
    /// Profile whose model writes.
    #[arg(short = 'p', long)]
    pub profile: Option<String>,
    /// Ask the model of a neo that runs elsewhere (see `neo --server`); Git still runs here.
    #[arg(long, value_name = "ADDRESS")]
    pub server: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum DbAction {
    /// Copy the SQLite database of the data folder into the empty PostgreSQL database named by
    /// `database.url_env` (stop the server first; the SQLite file is left untouched).
    CopyToPostgres,
    /// Bind the PostgreSQL database to this data folder, after either was restored or moved: the server refuses to
    /// start on a folder that is not the one of its database.
    UseThisFolder,
    /// The folders of the tools' disk that belong to another agent than `neo`, one per line (`agent NAME`,
    /// `folder NAME KEY`): what the installer reads when it gives each agent its own tool daemon.
    AgentFolders,
}

#[derive(Debug, Subcommand)]
pub enum ModelsAction {
    /// List the declared models (the default).
    List,
    /// Download what models.dev knows of the models released since this version: effort levels, prices, context, vision.
    Update {
        /// Read a downloaded https://models.dev/api.json instead (a machine without Internet access).
        #[arg(long, value_name = "FILE")]
        file: Option<String>,
        /// Forget what was downloaded: back to the built-in tables.
        #[arg(long, conflicts_with = "file")]
        reset: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum AgentsAction {
    /// List the agents and the files that cannot be read (the default).
    List,
    /// Write `<data folder>/agents/<name>.md` from a template (never overwrites).
    New {
        /// 1-40 characters of a-z, 0-9, - and _.
        name: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum StudioAction {
    /// What is installed.
    Status {
        /// Machine-readable output.
        #[arg(long)]
        json: bool,
    },
    /// Download an editor (draw.io release from jgraph, Mermaid, Excalidraw and ffmpeg from npm), check its pinned
    /// SHA-256 / SHA-512 and put it in service.
    Install {
        /// The editor to install: `drawio`, `mermaid`, `excalidraw`, `ffmpeg`, or `drawio-mcp` (the draw.io MCP server, via npm).
        editor: String,
        /// Install from a local file instead of downloading (closed network): the `draw.war` for draw.io, a
        /// folder holding the npm `.tgz` archives for the others. The same digests are required.
        #[arg(long, value_name = "FILE")]
        from: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum PluginsAction {
    /// List the plugins with their state.
    #[command(visible_alias = "ls")]
    List {
        /// Only enabled plugins.
        #[arg(long)]
        enabled: bool,
        /// Hide bundled plugins (same as --no-bundled).
        #[arg(long)]
        user: bool,
        /// Hide bundled plugins.
        #[arg(long)]
        no_bundled: bool,
        /// One compact line per plugin.
        #[arg(long)]
        plain: bool,
        /// Machine-readable output.
        #[arg(long)]
        json: bool,
    },
    /// Details of one plugin.
    #[command(visible_alias = "info")]
    Show {
        /// Plugin name or key.
        name: String,
    },
    /// Declared and granted capabilities (of one plugin, or of all).
    Capabilities { name: Option<String> },
    /// Admission checks of a plugin directory (exit code 1 when it fails).
    Validate {
        /// Path to the plugin directory.
        path: String,
        #[arg(long)]
        json: bool,
    },
    /// Static checks of one plugin (a path or an installed id).
    Doctor {
        #[arg(default_value = ".")]
        target: String,
        /// Exit with code 1 when a check fails.
        #[arg(long)]
        ci: bool,
    },
    /// Install a plugin from Git: `owner/repo[/subdir]`, a Git URL, `https://github.com/o/r/tree/main/dir`.
    Install {
        identifier: String,
        /// Replace an existing plugin (the old tree is kept in plugins-backup/) and accept a `caution` scan.
        #[arg(short = 'f', long)]
        force: bool,
        /// Install exactly this commit (40 hexadecimal characters).
        #[arg(long = "ref", value_name = "SHA")]
        reference: Option<String>,
        /// Install even if the catalog kill list recalls the plugin (not recommended).
        #[arg(long)]
        allow_removed: bool,
        /// Accepted for compatibility: neo never installs Python dependencies.
        #[arg(long, conflicts_with = "yes_deps")]
        no_deps: bool,
        /// Accepted for compatibility: neo never installs Python dependencies.
        #[arg(long)]
        yes_deps: bool,
        /// Enable it right after installing.
        #[arg(long, conflicts_with = "no_enable")]
        enable: bool,
        /// Do not enable it (and do not ask).
        #[arg(long)]
        no_enable: bool,
    },
    /// Remove an installed plugin and every trace of it in config.yaml.
    #[command(visible_aliases = ["rm", "uninstall"])]
    Remove { name: String },
    /// Enable a plugin (adds it to plugins.enabled, removes it from plugins.disabled).
    Enable { name: String },
    /// Disable a plugin (adds it to plugins.disabled, removes it from plugins.enabled).
    Disable { name: String },
}

#[derive(Debug, Subcommand)]
pub enum SkillsAction {
    /// The skills the agent wrote and the state of their current version.
    List,
    /// What the checks found, the history and the text of one of them.
    Show { name: String },
    /// Put the current version in use.
    Accept {
        name: String,
        /// The version read, as `show` prints it: needed when the checks found something.
        #[arg(long, value_name = "HASH")]
        version: Option<String>,
        #[arg(long, value_name = "TEXT", default_value = "")]
        reason: String,
    },
    /// Stop using it, keeping it.
    Deprecate {
        name: String,
        #[arg(long, value_name = "TEXT", default_value = "")]
        reason: String,
    },
    /// Withdraw it: its text is never accepted again.
    Revoke {
        name: String,
        #[arg(long, value_name = "TEXT", default_value = "")]
        reason: String,
    },
    /// Go back to the last approved version.
    Rollback { name: String },
    /// Run its fixtures against the model (one call per case).
    Evaluate { name: String },
}

#[derive(Debug, Subcommand)]
pub enum SessionsAction {
    /// Recent sessions (scheduled runs and board work excluded).
    List {
        /// How many to show.
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: u32,
        /// Include archived sessions.
        #[arg(long)]
        all: bool,
    },
    /// The last messages of a session.
    Show {
        session: String,
        /// How many messages.
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: u32,
    },
    /// Rename a session.
    Rename {
        session: String,
        #[arg(required = true, num_args = 1..)]
        title: Vec<String>,
    },
    /// The traces of a session: model calls, tools, approvals and sub-agents of its turns, with their
    /// durations. No message, argument or result is recorded.
    Trace {
        session: String,
        /// A trace (its id or the first characters of it); without it, the list of traces.
        trace: Option<String>,
        /// The trace as an OTLP/JSON document, ready to post to a collector.
        #[arg(long)]
        otlp: bool,
        /// Everything a piece of work went through, restarts included: a trace, a run, a workflow, a Matrix run
        /// or a sub-agent (its id). With `--otlp`, every trace of it in one document.
        #[arg(long, value_name = "ID", conflicts_with = "trace")]
        timeline: Option<String>,
    },
    /// The last turns of a session and their tool calls; which one was cut off and waits.
    Runs { session: String },
    /// Say whether a call of unknown outcome took effect, after checking.
    Reconcile {
        session: String,
        /// The number of the call, as `neo sessions runs` shows it.
        step: i64,
        /// It did happen: it will not be run again.
        #[arg(
            long,
            required_unless_present = "not_done",
            conflicts_with = "not_done"
        )]
        done: bool,
        /// It did not happen: it may be run again.
        #[arg(long)]
        not_done: bool,
        /// What you saw, for the agent.
        #[arg(long)]
        note: Option<String>,
    },
    /// Go on with the turn that was cut off, in this terminal. Nothing already done is run again.
    Resume {
        session: String,
        /// Resume this workflow instead of the turn (its id, as `neo sessions workflows` shows it).
        #[arg(long, value_name = "RUN")]
        workflow: Option<String>,
    },
    /// The workflows of a session and the state of their tasks.
    Workflows { session: String },
    /// Give up the turn that was cut off.
    Abandon { session: String },
    /// Delete a session and its messages.
    Delete {
        session: String,
        /// Do not ask.
        #[arg(short = 'y', long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    /// The path of config.yaml.
    Path,
    /// The content of config.yaml (secrets live in .env, never there).
    Show,
    /// The effective value of a setting (`tools.max_rounds`), or the whole section (`tools`).
    Get {
        /// Dotted key, e.g. `skills.agent_create`.
        key: String,
    },
    /// Change one setting. The value is JSON or YAML text (`true`, `42`, `[a, b]`), else a string.
    Set {
        /// Dotted key, e.g. `tools.envs`.
        key: String,
        /// The new value.
        value: String,
    },
    /// Remove one setting (it falls back to its default).
    Unset {
        /// Dotted key.
        key: String,
    },
    /// Check that config.yaml loads (what the server and `neo` check at startup).
    Validate,
}

#[derive(Debug, Subcommand)]
pub enum OracleAction {
    /// Settings, conversation, work board and notes (the default).
    Status {
        /// Also the closed work.
        #[arg(short, long)]
        all: bool,
        /// Print one JSON object (what the web page reads).
        #[arg(long)]
        json: bool,
    },
    /// Send a message to Oracle and print its answer. Work it delegates runs in this process: the command
    /// waits for the reports and prints what Oracle makes of them (Ctrl-C stops waiting; that work fails).
    Say {
        /// The message (`-` reads stdin).
        text: String,
    },
    /// Start a new conversation (the previous one stays readable as a session).
    New,
    /// The work board: what Oracle delegated, its state and the start of each report.
    #[command(visible_alias = "board")]
    Work {
        /// Also the closed work.
        #[arg(short, long)]
        all: bool,
    },
    /// One piece of work in full: its session and its last report.
    Show {
        /// The work id (`#` optional).
        id: String,
    },
    /// Close a piece of work (its session goes to the archives if Oracle opened it and nobody wrote in it).
    Close {
        /// The work id (`#` optional).
        id: String,
    },
    /// The morning brief, now, in the current conversation.
    Brief,
    /// The night pass, now: Oracle rereads its work and rewrites its notes.
    Night,
    /// Oracle's notes: print them, replace them (`--set`) or add a line (`--append`).
    Notes {
        /// The new notes (`-` reads stdin).
        #[arg(long, conflicts_with = "append")]
        set: Option<String>,
        /// A line added at the end.
        #[arg(long)]
        append: Option<String>,
    },
    /// Turn Oracle on.
    On,
    /// Turn Oracle off (the work keeps running; no report is delivered, no brief, no night pass).
    Off,
    /// Change one setting: profile, ask_first, continue_sessions, archive_done, daily_reset,
    /// brief_time, night_time, timezone, max_rounds, enabled.
    Set {
        key: String,
        /// `true`/`false`, a number, or text (`""` turns a time off).
        value: String,
    },
}

/// Where the file and command tools of a chat in the terminal work: the names of [`AcpTools`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum ChatTools {
    /// The sandbox when it is set up (`tools.enabled`), else no files and no commands.
    #[default]
    Auto,
    /// The current folder, on this machine, without isolation.
    #[value(alias = "editor")]
    Local,
    /// The tool daemon.
    Sandbox,
    /// No tools.
    None,
}

/// Where the file and command tools of `neo acp` work.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum AcpTools {
    /// The sandbox when it is set up (`tools.enabled`), else the editor.
    #[default]
    Auto,
    /// The folder open in the editor, on this machine, without isolation.
    #[value(alias = "local")]
    Editor,
    /// The tool daemon.
    Sandbox,
    /// No tools.
    None,
}

/// The editors `neo acp install` knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Editor {
    Zed,
    Jetbrains,
}

#[derive(Debug, Clone, Subcommand)]
pub enum AcpAction {
    /// Declare neo as an agent in the settings of an editor (the rest of the file is kept as it is).
    /// `--tools`, `--profile` and `--model`, given before `install`, are kept in the declaration.
    Install {
        editor: Editor,
        /// Show what would be added, write nothing.
        #[arg(long)]
        print: bool,
        /// The settings file, when it is not in the usual place.
        #[arg(long, value_name = "FILE")]
        file: Option<std::path::PathBuf>,
    },
}

#[derive(Debug, Clone, Default, Args)]
pub struct AcpArgs {
    #[command(subcommand)]
    pub action: Option<AcpAction>,
    /// Where files are read and commands run.
    #[arg(long, value_enum, default_value_t)]
    pub tools: AcpTools,
    /// Agent (profile) of the new conversations.
    #[arg(short = 'p', long)]
    pub profile: Option<String>,
    /// Model of the new conversations.
    #[arg(short = 'm', long)]
    pub model: Option<String>,
    /// Choose the provider, the model and its key, then leave (what an editor runs to sign in).
    #[arg(long)]
    pub setup: bool,
}

#[derive(Debug, Subcommand)]
pub enum ComputerAction {
    /// Lend this computer until Ctrl-C. Each program asks for your agreement, in the conversation. Password managers,
    /// system settings, terminals and neo's own page stay out of reach.
    Share(ComputerShareArgs),
    /// Say whether the screen can be seen, and which open programs would be lent.
    Check {
        /// The programs you would lend, separated by commas.
        #[arg(long, value_delimiter = ',', value_name = "PROGRAM")]
        only: Vec<String>,
    },
}

#[derive(Debug, Default, Args)]
pub struct ComputerShareArgs {
    /// The neo your conversations are on (see `neo --server`).
    #[arg(long, value_name = "ADDRESS")]
    pub server: String,
    /// Lend only these programs, separated by commas (part of a name is enough); everything else is black.
    #[arg(long, value_delimiter = ',', value_name = "PROGRAM")]
    pub only: Vec<String>,
    /// The name shown in the conversation (default: the one of this computer).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum McpAction {
    /// Serve conversations, memory, project documents and tasks to another agent, on stdin/stdout.
    Serve(McpServeArgs),
}

#[derive(Debug, Default, Args)]
pub struct McpServeArgs {
    /// Offer only these, separated by commas (default: all).
    #[arg(long, value_enum, value_delimiter = ',', value_name = "WHAT")]
    pub only: Vec<McpGroup>,
    /// Also let it add tasks, comments and memories; you are asked each time.
    #[arg(long)]
    pub write: bool,
    /// Profile whose conversations, memory and projects are read (default: the root profile).
    #[arg(short = 'p', long)]
    pub profile: Option<String>,
    /// Read a neo that runs elsewhere (see `neo --server`).
    #[arg(long, value_name = "ADDRESS")]
    pub server: Option<String>,
}

/// Ce que `neo mcp serve` partage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum McpGroup {
    Conversations,
    Memory,
    Documents,
    Tasks,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn studio_commands_parse() {
        let c = Cli::try_parse_from(["neo", "studio", "install", "drawio", "--from", "draw.war"])
            .unwrap();
        assert!(matches!(
            c.command,
            Some(Command::Studio {
                action: StudioAction::Install { from: Some(_), .. }
            })
        ));
        let c = Cli::try_parse_from(["neo", "studio", "status", "--json"]).unwrap();
        assert!(matches!(
            c.command,
            Some(Command::Studio {
                action: StudioAction::Status { json: true }
            })
        ));
        assert!(Cli::try_parse_from(["neo", "studio"]).is_err());
    }

    #[test]
    fn the_tools_of_the_machine_are_only_there_when_asked() {
        let tools = |args: &[&str]| {
            let all = ["neo"].iter().chain(args);
            let cli = Cli::try_parse_from(all).unwrap().normalize().unwrap();
            match cli.command {
                Some(Command::Chat(c)) => c.tools,
                _ => cli.chat.tools,
            }
        };
        assert_eq!(tools(&[]), ChatTools::Auto);
        assert_eq!(tools(&["--tools", "local"]), ChatTools::Local);
        assert_eq!(tools(&["--tools", "local", "chat"]), ChatTools::Local);
        assert_eq!(tools(&["chat", "--tools", "editor"]), ChatTools::Local);
        let acp = Cli::try_parse_from(["neo", "acp", "--tools", "local"]).unwrap();
        assert!(matches!(acp.command, Some(Command::Acp(a)) if a.tools == AcpTools::Editor));
    }

    #[test]
    fn the_binary_is_named_neo_and_the_definition_is_valid() {
        let c = Cli::command();
        assert_eq!(c.get_name(), "neo");
        c.clone().debug_assert();
    }

    #[test]
    fn chat_options_work_on_both_sides_of_chat() {
        let parse = |a: &[&str]| Cli::try_parse_from(a).unwrap().normalize();
        let c = parse(&[
            "neo", "-p", "work", "-m", "fast", "chat", "-q", "hi", "-m", "big",
        ])
        .unwrap();
        match c.command {
            Some(Command::Chat(a)) => {
                assert_eq!(a.profile.as_deref(), Some("work"));
                assert_eq!(a.model.as_deref(), Some("big"));
                assert_eq!(a.query.as_deref(), Some("hi"));
            }
            _ => panic!("chat"),
        }
        assert!(parse(&["neo", "-c", "chat", "-r", "x"]).is_err());
        assert!(parse(&["neo", "-p", "work", "sessions", "list"]).is_err());
        assert!(parse(&["neo", "sessions", "list"]).is_ok());
    }

    #[test]
    fn a_bare_message_gets_the_way_to_send_it() {
        let hint = |a: &[&str]| message_hint(&Cli::try_parse_from(a).unwrap_err());
        assert!(hint(&["neo", "what time is it"])
            .unwrap()
            .contains(r#"neo -q "what time is it""#));
        assert!(hint(&["neo", "chat", "bonjour"])
            .unwrap()
            .contains("bonjour"));
        // A typo keeps clap's own suggestion; an unknown option is not a message.
        assert_eq!(hint(&["neo", "sesions"]), None);
        assert_eq!(hint(&["neo", "--nope"]), None);
    }

    #[test]
    fn upstream_style_invocations_parse() {
        let c = Cli::try_parse_from(["neo", "-q", "hello", "-m", "fast"]).unwrap();
        assert_eq!(c.chat.query.as_deref(), Some("hello"));
        assert_eq!(c.chat.model.as_deref(), Some("fast"));
        let c = Cli::try_parse_from(["neo", "chat", "-q", "hi", "--yolo", "-Q"]).unwrap();
        match c.command {
            Some(Command::Chat(a)) => assert!(a.yolo && a.quiet && a.query.is_some()),
            _ => panic!("chat"),
        }
        let c = Cli::try_parse_from(["neo", "--continue"]).unwrap();
        assert!(c.chat.continue_last);
        let c = Cli::try_parse_from(["neo", "-r", "2026"]).unwrap();
        assert_eq!(c.chat.resume.as_deref(), Some("2026"));
        assert!(Cli::try_parse_from(["neo", "-r", "x", "-c"]).is_err());
        let c = Cli::try_parse_from(["neo", "sessions", "list", "-n", "5"]).unwrap();
        assert!(matches!(
            c.command,
            Some(Command::Sessions {
                action: SessionsAction::List { limit: 5, .. }
            })
        ));
        assert!(Cli::try_parse_from(["neo", "version"]).is_ok());
        let c = Cli::try_parse_from(["neo", "oracle"]).unwrap();
        assert!(matches!(c.command, Some(Command::Oracle { action: None })));
        let c = Cli::try_parse_from(["neo", "oracle", "say", "hello"]).unwrap();
        assert!(matches!(
            c.command,
            Some(Command::Oracle {
                action: Some(OracleAction::Say { .. })
            })
        ));
        let c = Cli::try_parse_from(["neo", "oracle", "board", "--all"]).unwrap();
        assert!(matches!(
            c.command,
            Some(Command::Oracle {
                action: Some(OracleAction::Work { all: true })
            })
        ));
        assert!(Cli::try_parse_from(["neo", "oracle", "set", "brief_time", ""]).is_ok());
        assert!(
            Cli::try_parse_from(["neo", "oracle", "notes", "--set", "a", "--append", "b"]).is_err()
        );
        let c = Cli::try_parse_from(["neo", "plugins", "ls", "--plain", "--no-bundled"]).unwrap();
        assert!(matches!(
            c.command,
            Some(Command::Plugins {
                action: Some(PluginsAction::List {
                    plain: true,
                    no_bundled: true,
                    ..
                })
            })
        ));
        let c = Cli::try_parse_from(["neo", "plugins"]).unwrap();
        assert!(matches!(c.command, Some(Command::Plugins { action: None })));
        assert!(Cli::try_parse_from(["neo", "plugins", "info", "x"]).is_ok());
        assert!(Cli::try_parse_from(["neo", "plugins", "doctor", "--ci"]).is_ok());
        let c = Cli::try_parse_from([
            "neo",
            "plugins",
            "install",
            "o/r",
            "--ref",
            &"a".repeat(40),
            "--force",
            "--enable",
        ])
        .unwrap();
        assert!(matches!(
            c.command,
            Some(Command::Plugins {
                action: Some(PluginsAction::Install {
                    force: true,
                    enable: true,
                    reference: Some(_),
                    ..
                })
            })
        ));
        assert!(Cli::try_parse_from([
            "neo",
            "plugins",
            "install",
            "o/r",
            "--enable",
            "--no-enable"
        ])
        .is_err());
        assert!(Cli::try_parse_from([
            "neo",
            "plugins",
            "install",
            "o/r",
            "--no-deps",
            "--yes-deps"
        ])
        .is_err());
        assert!(Cli::try_parse_from(["neo", "plugins", "uninstall", "x"]).is_ok());
    }
}

#[derive(Debug, Subcommand)]
pub enum FeedAction {
    /// Add a free line to the feed (a deploy, a backup, a home-made alert).
    Post {
        /// The line shown in the feed (200 characters at most).
        title: String,
        /// A short status shown as a badge (e.g. `failed` raises the alert).
        #[arg(long)]
        status: Option<String>,
        /// An http(s) link the line points to.
        #[arg(long)]
        link: Option<String>,
    },
}
