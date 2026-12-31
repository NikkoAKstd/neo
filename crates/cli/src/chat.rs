//! Une conversation : une session stockée, des tours exécutés dans le processus.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use neo_core::trace::SpanStatus;
use neo_core::{AgentEvent, TurnOutcome};
use neo_extensions::commands::{self, Command};
use neo_extensions::skills::preprocess::SlashCommand;
use neo_server::methods::{auto_title, slash};
use neo_server::runs::{RunContext, RunEnd};
use neo_server::subagents::LocalEvent;
use neo_server::tracing::Why;
use neo_store::{NewMessage, Role, SessionId, SessionRecord};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::engine::Engine;
use crate::json_out::{Collected, JsonRenderer, OutputFormat};
use crate::render::{put, Renderer, Sink};
use crate::term::Terminal;
use crate::{cli_err, CliError, Result};

/// Mémoire tampon entre le noyau et le rendu.
const EVENT_BUFFER: usize = 16;

#[derive(Debug, Clone, Default)]
pub struct ChatOpts {
    pub profile: Option<String>,
    /// Modèle demandé (`-m`), déjà validé.
    pub model: Option<String>,
    pub cwd: Option<String>,
    /// Le dossier de cette machine où travaillent les outils locaux (`--tools local`), pour toutes les sessions.
    pub folder: Option<PathBuf>,
    pub yolo: bool,
    /// Mode plan : outils de lecture seulement jusqu'à l'approbation d'un plan.
    pub plan: bool,
    /// Plafonds d'un tour (`--max-turns`, `--max-tokens`, `--max-budget-usd`).
    pub max_turns: Option<usize>,
    pub max_tokens: Option<u64>,
    pub max_budget_usd: Option<f64>,
    /// Seulement la réponse sur stdout.
    pub quiet: bool,
    pub show_reasoning: bool,
    pub color: bool,
    /// Met les réponses en forme sur stdout, pour cette largeur de terminal ; `None` : Markdown brut.
    pub markdown: Option<usize>,
    /// `json` / `stream-json` : stdout ne reçoit que du JSON.
    pub output: OutputFormat,
}

/// Comment un tour s'est terminé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnEnd {
    Completed { usage: Option<(u32, u32)> },
    Interrupted,
    Failed(String),
}

impl TurnEnd {
    /// Code de sortie d'une requête unique : 0, 130 (interrompu), 1 (échec).
    pub fn exit_code(&self) -> u8 {
        match self {
            TurnEnd::Completed { .. } => 0,
            TurnEnd::Interrupted => 130,
            TurnEnd::Failed(_) => 1,
        }
    }
}

pub struct Chat {
    pub engine: Arc<Engine>,
    pub term: Arc<dyn Terminal>,
    pub out: Sink,
    pub err: Sink,
    pub opts: ChatOpts,
    pub session: SessionRecord,
    /// Ce que le dernier tour a produit (rempli en sortie JSON).
    pub last: Option<Collected>,
    /// Ce qui a arrêté le dernier tour (budget), s'il l'a été.
    pub stopped_by: Option<neo_core::budget::Limit>,
    /// The last turn failed on something that may not happen again (network, rate limit, server error).
    pub retryable: bool,
    /// What the sub-agents of the session send while no turn runs, once [`Chat::listen`] asked for it.
    reports: Option<mpsc::UnboundedReceiver<LocalEvent>>,
    /// The work that the report the next turn reads is about.
    reported: Option<String>,
}

impl Chat {
    /// Une nouvelle session (profil, modèle, dossier de travail de `opts`).
    pub async fn start(
        engine: Arc<Engine>,
        term: Arc<dyn Terminal>,
        out: Sink,
        err: Sink,
        opts: ChatOpts,
    ) -> Result<Chat> {
        let session = new_session(&engine, &opts).await?;
        let chat = Chat {
            engine,
            term,
            out,
            err,
            opts,
            session,
            last: None,
            stopped_by: None,
            retryable: false,
            reports: None,
            reported: None,
        };
        chat.apply_yolo();
        chat.apply_plan();
        chat.open_folder();
        Ok(chat)
    }

    /// Reprend une session existante.
    pub fn resume(
        engine: Arc<Engine>,
        term: Arc<dyn Terminal>,
        out: Sink,
        err: Sink,
        opts: ChatOpts,
        session: SessionRecord,
    ) -> Chat {
        let chat = Chat {
            engine,
            term,
            out,
            err,
            opts,
            session,
            last: None,
            stopped_by: None,
            retryable: false,
            reports: None,
            reported: None,
        };
        chat.apply_yolo();
        chat.apply_plan();
        chat.open_folder();
        chat
    }

    /// From now on this chat runs the turns that follow a background work of sub-agents (a fan-out, a
    /// `delegate_task`), in front of the person, instead of the engine behind their back.
    pub fn listen(&mut self) {
        let (tx, rx) = mpsc::unbounded_channel();
        let sink = Box::new(move |ev| tx.send(ev).is_ok());
        self.engine.state.sessions.set_local(sink);
        self.reports = Some(rx);
    }

    pub(crate) fn id(&self) -> SessionId {
        self.session.id.clone()
    }

    /// Pose les plafonds de `opts` sur la session, avec les prix de son modèle. Une erreur claire si
    /// un plafond en dollars n'a pas de prix à compter.
    fn apply_budget(&self, model: &str) -> Result<()> {
        let o = &self.opts;
        let mut b = neo_core::budget::TurnBudget {
            max_rounds: o.max_turns,
            max_tokens: o.max_tokens,
            max_cost_usd: o.max_budget_usd,
            ..Default::default()
        };
        if let Some(c) = o.max_budget_usd {
            if !(c.is_finite() && c > 0.0) {
                return Err(CliError(
                    "--max-budget-usd must be a positive number".into(),
                ));
            }
        }
        if o.max_turns == Some(0) || o.max_tokens == Some(0) {
            return Err(CliError(
                "--max-turns and --max-tokens must be at least 1".into(),
            ));
        }
        if let Some(price) = self.price(model) {
            b.price = price;
        } else if o.max_budget_usd.is_some() {
            return Err(CliError(format!(
                "--max-budget-usd needs a price: set price_input and price_output (dollars per million tokens) on model {model:?} in config.yaml"
            )));
        }
        self.engine
            .state
            .sessions
            .budgets
            .set(&self.session.id.0, Some(b));
        Ok(())
    }

    /// Le prix du modèle, si `price_input` et `price_output` sont déclarés.
    pub fn price(&self, model: &str) -> Option<neo_core::model_meta::Price> {
        let m = self.engine.config.effective_models();
        let m = m.get(model)?;
        m.price_input.zip(m.price_output)?;
        self.engine.config.model_price(model)
    }

    fn apply_plan(&self) {
        self.engine
            .state
            .sessions
            .plan_modes
            .set(&self.session.id.0, self.opts.plan);
    }

    /// Active ou coupe le mode plan de la session courante.
    pub fn set_plan(&mut self, on: bool) -> bool {
        self.opts.plan = on;
        self.engine
            .state
            .sessions
            .plan_modes
            .set(&self.session.id.0, on)
    }

    /// Le mode plan est-il actif sur la session (l'agent l'éteint lui-même à l'approbation) ?
    pub fn plan_on(&self) -> bool {
        self.engine
            .state
            .sessions
            .plan_modes
            .is_on(&self.session.id.0)
    }

    /// Gives the folder of `--tools local` to the session.
    fn open_folder(&self) {
        let local = &self.engine.state.sessions.local_tools;
        let (Some(local), Some(folder)) = (local, &self.opts.folder) else {
            return;
        };
        if let Err(e) = local.open(&self.session.id.0, folder) {
            self.note(&format!("neo: {e}"));
        }
    }

    fn apply_yolo(&self) {
        self.engine
            .state
            .sessions
            .registry
            .set_yolo(&self.session.id.0, self.opts.yolo);
    }

    pub fn set_yolo(&mut self, on: bool) -> bool {
        let ok = self
            .engine
            .state
            .sessions
            .registry
            .set_yolo(&self.session.id.0, on);
        if ok {
            self.opts.yolo = on;
        }
        ok
    }

    /// Passe à une autre session (`/new`, `/resume`).
    pub fn switch_to(&mut self, session: SessionRecord) {
        // Le yolo d'une session ne suit pas dans la suivante, sauf s'il vient de `--yolo`.
        self.engine
            .state
            .sessions
            .registry
            .set_yolo(&self.session.id.0, false);
        self.engine
            .state
            .sessions
            .plan_modes
            .set(&self.session.id.0, false);
        self.session = session;
        self.apply_yolo();
        self.apply_plan();
        self.open_folder();
    }

    pub async fn new_session(&mut self) -> Result<()> {
        let rec = new_session(&self.engine, &self.opts).await?;
        self.switch_to(rec);
        Ok(())
    }

    /// Moves to a new session of the mode Code, on the choice `start`. Its folder is still to be made.
    pub async fn new_code_session(&mut self, start: &neo_server::code::Start) -> Result<()> {
        let profile = self.opts.profile.as_deref();
        let model = match &self.opts.model {
            Some(m) => Some(self.engine.validate_model(m, profile)?),
            None => None,
        };
        let layer = &self.engine.state.sessions;
        let rec = layer
            .new_code_session(profile, model, None, start)
            .await
            .map_err(|e| CliError(e.message.to_string()))?;
        self.switch_to(rec);
        Ok(())
    }

    /// Un tour, interrompu par Ctrl-C (un second Ctrl-C quitte aussitôt).
    pub async fn send(&mut self, text: &str) -> Result<TurnEnd> {
        let cancel = CancellationToken::new();
        let watcher = tokio::spawn(watch_ctrl_c(cancel.clone()));
        let end = self.turn(text, cancel).await;
        watcher.abort();
        end
    }

    /// A turn, then, for as long as sub-agents it started are at work, one more turn for each of their
    /// reports. Cancelling stops them too; what they had done is kept in the conversation.
    pub async fn turn(&mut self, text: &str, cancel: CancellationToken) -> Result<TurnEnd> {
        let end = self.send_with(text, cancel.clone()).await?;
        self.reports_after(end, cancel).await
    }

    /// The turn that goes on with one cut off: `prompt` is what the run journal knows, not something
    /// the person typed.
    pub(crate) async fn resume_turn(
        &mut self,
        prompt: &str,
        cancel: CancellationToken,
    ) -> Result<TurnEnd> {
        let end = self.render(prompt, true, cancel.clone()).await?;
        self.reports_after(end, cancel).await
    }

    /// The turns that follow work already in the background (a workflow resumed from the command
    /// line).
    pub(crate) async fn follow_reports(&mut self, cancel: CancellationToken) -> Result<TurnEnd> {
        self.reports_after(TurnEnd::Completed { usage: None }, cancel)
            .await
    }

    async fn reports_after(
        &mut self,
        mut end: TurnEnd,
        cancel: CancellationToken,
    ) -> Result<TurnEnd> {
        while let Some(report) = self.next_report(&cancel).await {
            if cancel.is_cancelled() {
                self.keep_hidden(&report).await?;
                end = TurnEnd::Interrupted;
                continue;
            }
            end = self.render(&report, true, cancel.clone()).await?;
        }
        // Stopped before any of them had something to report.
        if cancel.is_cancelled() && matches!(end, TurnEnd::Completed { .. }) {
            end = TurnEnd::Interrupted;
        }
        Ok(end)
    }

    /// Waits for the next report of the session's sub-agents, showing where they stand; `None`: nothing
    /// left to wait for.
    async fn next_report(&mut self, cancel: &CancellationToken) -> Option<String> {
        let st = crate::ui::Style::new(self.opts.color);
        let shown = !self.opts.quiet && !self.opts.output.is_json();
        let color = self.opts.color;
        let err = self.err.clone();
        let mut ticker = None;
        let mut titles: Vec<String> = Vec::new();
        self.wait_report(cancel, &mut |w| match w {
            Waiting::Started => {
                if shown && color && ticker.is_none() {
                    let t = crate::status::Ticker::start();
                    t.show("waiting for the sub-agents (Ctrl-C stops them)");
                    ticker = Some(t);
                }
            }
            Waiting::Run(v) if shown => {
                let run = crate::fan::Run::read(v);
                if run.over() {
                    crate::status::clear();
                    put(&err, &format!("{}\n", run.summary(st)));
                } else if let Some(t) = &ticker {
                    t.scene(Box::new(move |age, width| run.scene(st, age, width)));
                } else if !color && !titles.contains(&run.title) {
                    // No drawing here (a file, a pipe): one line when it starts.
                    put(
                        &err,
                        &format!("  {}: {}\n", neo_core::fan_out::NAME, run.title),
                    );
                    titles.push(run.title);
                }
            }
            Waiting::Run(_) => {}
        })
        .await
    }

    /// The next report of the session's sub-agents, `watch` told what happens meanwhile; `None`: nothing
    /// left to wait for. Cancelling stops the sub-agents, whose last words still come.
    pub(crate) async fn wait_report(
        &mut self,
        cancel: &CancellationToken,
        watch: &mut (dyn FnMut(Waiting) + Send),
    ) -> Option<String> {
        /// An interrupted work reports what it has within this time, or not at all.
        const LAST_WORDS: Duration = Duration::from_secs(10);
        let rx = self.reports.as_mut()?;
        let layer = self.engine.state.sessions.clone();
        let subagents = layer.subagents.clone()?;
        let sid = self.session.id.0.clone();
        let mut stopped_at = None;
        loop {
            // First what already arrived: a report is sent before its work stops being awaited.
            let awaited = subagents.awaited(&sid);
            let event = match rx.try_recv() {
                Ok(ev) => ev,
                Err(_) if !awaited => return None,
                Err(_) => {
                    watch(Waiting::Started);
                    tokio::select! {
                        ev = rx.recv() => match ev {
                            Some(ev) => ev,
                            None => return None,
                        },
                        () = cancel.cancelled(), if stopped_at.is_none() => {
                            stopped_at = Some(Instant::now());
                            stop_all(&layer, &sid);
                            continue;
                        }
                        () = tokio::time::sleep(Duration::from_millis(200)) => {
                            if stopped_at.is_some_and(|t| t.elapsed() > LAST_WORDS) {
                                subagents.interrupt_parent(&sid);
                                return None;
                            }
                            continue;
                        }
                    }
                }
            };
            match event {
                LocalEvent::Run { run, .. } => watch(Waiting::Run(&run)),
                LocalEvent::Report { parent, text, of } if parent == sid => {
                    self.reported = of;
                    return Some(text);
                }
                // Another session (left meanwhile): it will find it when it is resumed.
                LocalEvent::Report { parent, text, .. } => {
                    let _ = append(&layer.store, &SessionId(parent), text, true).await;
                }
            }
        }
    }

    /// Takes the reports from `rx` (a front-end that routes them itself, see the editor's).
    pub(crate) fn listen_on(&mut self, rx: mpsc::UnboundedReceiver<LocalEvent>) {
        self.reports = Some(rx);
    }

    /// The turn that reads a report of sub-agents: nobody typed it, the history does not show it.
    pub(crate) async fn follow(
        &mut self,
        report: &str,
        cancel: CancellationToken,
        on_event: &mut (dyn FnMut(AgentEvent) + Send),
    ) -> Result<std::result::Result<TurnOutcome, neo_core::AgentError>> {
        self.run_message(report, true, cancel, on_event).await
    }

    pub(crate) async fn keep_hidden(&self, text: &str) -> Result<()> {
        append(self.engine.store(), &self.id(), text.to_owned(), true).await?;
        Ok(())
    }

    /// Un tour avec un jeton d'annulation donné.
    pub async fn send_with(&mut self, text: &str, cancel: CancellationToken) -> Result<TurnEnd> {
        self.render(text, false, cancel).await
    }

    /// `hidden`: a text nobody typed (the report of sub-agents), which the history does not show.
    async fn render(
        &mut self,
        text: &str,
        hidden: bool,
        cancel: CancellationToken,
    ) -> Result<TurnEnd> {
        self.retryable = false;
        let sid = self.session.id.0.clone();
        let (result, seen) = if self.opts.output.is_json() {
            let mut jr = JsonRenderer::new(self.out.clone(), self.opts.output);
            jr.init(&sid);
            let result = self
                .run_message(text, hidden, cancel, &mut |ev| jr.handle(ev))
                .await?;
            let seen = crate::render::Seen {
                error: jr.got.error.clone(),
                interrupted: jr.got.interrupted,
                usage: jr.got.usage,
            };
            if let Ok(TurnOutcome::Completed { usage: Some(u), .. }) = &result {
                jr.got.cached = u.cached;
            }
            self.last = Some(jr.got);
            (result, seen)
        } else {
            let mut renderer = Renderer::new(
                self.out.clone(),
                self.err.clone(),
                self.opts.quiet,
                self.opts.show_reasoning,
                self.opts.color,
            )
            .with_waiting_line();
            if let Some(width) = self.opts.markdown {
                renderer = renderer.with_markdown(width);
            }
            let result = self
                .run_message(text, hidden, cancel, &mut |ev| renderer.handle(ev))
                .await?;
            renderer.finish();
            (result, renderer.seen().clone())
        };
        Ok(match result {
            Ok(TurnOutcome::Completed { usage, .. }) => TurnEnd::Completed {
                usage: usage.map(|u| (u.prompt, u.completion)).or(seen.usage),
            },
            Ok(TurnOutcome::Interrupted { .. }) => TurnEnd::Interrupted,
            Err(e) => {
                self.retryable = e.is_retryable();
                TurnEnd::Failed(seen.error.unwrap_or_else(|| e.to_string()))
            }
        })
    }

    /// Le cœur d'un tour : enregistre le message (un texte VIDE rejoue le dernier message stocké, sans
    /// en ajouter : reprise d'un tour qui a échoué), lance l'agent, remet chaque événement à `on_event`
    /// (dans l'ordre), pose le titre et note ce qui a arrêté le tour. Sans rendu : c'est à l'appelant
    /// de montrer les événements (terminal, JSON, ACP…).
    pub async fn run_events(
        &mut self,
        text: &str,
        cancel: CancellationToken,
        on_event: &mut (dyn FnMut(AgentEvent) + Send),
    ) -> Result<std::result::Result<TurnOutcome, neo_core::AgentError>> {
        self.run_message(text, false, cancel, on_event).await
    }

    /// The custom commands of the project: `.neo/commands` in the working folder, or above it up to the root of the
    /// repository.
    fn project_commands(&self) -> Vec<Command> {
        let from = match &self.session.cwd {
            Some(c) => PathBuf::from(c),
            None => std::env::current_dir().unwrap_or_default(),
        };
        for folder in from.ancestors() {
            let dir = folder.join(".neo").join(commands::DIR);
            if dir.is_dir() {
                return commands::load(&dir).0;
            }
            if folder.join(".git").exists() {
                break;
            }
        }
        Vec::new()
    }

    /// The commands that come on top of those of neo: of the project, then custom, then of the skills.
    pub async fn more_commands(&self) -> Vec<SlashCommand> {
        let mut all: Vec<SlashCommand> = self
            .project_commands()
            .into_iter()
            .map(Into::into)
            .collect();
        if let Some(e) = &self.engine.state.sessions.extensions {
            for c in e.slash_commands(&self.session.profile).await {
                if !all.iter().any(|a| a.slug == c.slug) {
                    all.push(c);
                }
            }
        }
        all
    }

    /// The message of a line that calls one of [`Chat::more_commands`].
    pub async fn expand(&self, line: &str) -> Option<String> {
        commands::called(line)?;
        match commands::expand(&self.project_commands(), line) {
            Some(m) => Some(m),
            None => {
                slash::expand_message(&self.engine.state.sessions, &self.session.id.0, line).await
            }
        }
    }

    async fn run_message(
        &mut self,
        text: &str,
        hidden: bool,
        cancel: CancellationToken,
        on_event: &mut (dyn FnMut(AgentEvent) + Send),
    ) -> Result<std::result::Result<TurnOutcome, neo_core::AgentError>> {
        let layer = self.engine.state.sessions.clone();
        let store = layer.store.clone();
        // Le profil et le dossier de travail de la session, comme au premier tour du serveur.
        let rec = store.get_session(&self.id()).await.map_err(cli_err)?;
        self.apply_budget(&rec.model)?;
        layer.activate_policy(&rec).await;
        layer.roots.set_cwd(&rec.id.0, rec.cwd.as_deref());
        // `/name …` becomes the text of the custom command or of the skill.
        let expanded = if hidden {
            None
        } else {
            self.expand(text).await
        };
        let text = expanded.unwrap_or_else(|| text.to_owned());
        // The row this turn answers: the one just written, or, on a retry, the last one of the person.
        let asked = if text.is_empty() {
            let (rows, _) = store.last_messages(&rec.id, 100).await.map_err(cli_err)?;
            rows.iter()
                .rev()
                .find(|m| m.role == Role::User)
                .map_or(0, |m| m.id)
        } else {
            append(&store, &rec.id, text.clone(), hidden).await?
        };

        // A code session works in a clone made before its first turn (or again after a pause).
        if let Some(code) = layer.code.get() {
            let made = tokio::select! {
                r = code.clone().ensure_whole(&rec.id.0) => r,
                _ = cancel.cancelled() => Err("interrupted".into()),
            };
            if let Err(e) = made {
                let e = format!("the working folder could not be made: {e}");
                on_event(AgentEvent::Error(e.clone()));
                return Ok(Err(neo_core::AgentError::Blocked(e)));
            }
        }

        // Written down before anything acts, as on the server, so that a crash or a closed terminal in
        // the middle is known for what it is.
        let journal = layer.runs.get();
        let mut run_id = None;
        if let Some(runs) = journal {
            let context = RunContext {
                owner: store.session_owner(&rec.id).await.ok().flatten(),
                profile: rec.profile.clone(),
                model: rec.model.clone(),
                plan_mode: layer.plan_modes.is_on(&rec.id.0),
                process: None,
            };
            run_id = runs.begin(&rec.id.0, asked, true, &context).await;
        }
        // Traced as on the server, under the id of its run.
        let tracing = layer.tracing.get();
        let reported = self.reported.take().filter(|_| hidden);
        let why = match (journal.and_then(|r| r.resumed_from(&rec.id.0)), reported) {
            (Some(run), _) => Why::after("resume", run),
            (None, Some(work)) => Why::after("report", work),
            (None, None) if hidden => Why::of("follow_up"),
            (None, None) => Why::default(),
        };
        let root = match tracing {
            Some(t) => t.begin_turn(&rec.id.0, run_id.as_deref(), &why).await,
            None => None,
        };

        let (tx, mut rx) = mpsc::channel::<AgentEvent>(EVENT_BUFFER);
        let interaction = layer.interaction.clone();
        let run = layer
            .agent
            .run_turn_persisted(&rec.id.0, cancel, tx, &*interaction);
        let mut tool_calls = 0u32;
        let drain = async {
            while let Some(ev) = rx.recv().await {
                tool_calls += u32::from(matches!(ev, AgentEvent::ToolComplete { .. }));
                on_event(ev);
            }
        };
        let (result, ()) = tokio::join!(run, drain);
        if let Some(t) = tracing {
            t.end_turn(&rec.id.0);
        }
        if let Some(mut root) = root {
            let (outcome, status) = match &result {
                Ok(TurnOutcome::Completed { usage, .. }) => {
                    if let Some(u) = usage {
                        root.set("gen_ai.usage.input_tokens", u.prompt);
                        root.set("gen_ai.usage.output_tokens", u.completion);
                    }
                    ("ok", SpanStatus::Ok)
                }
                Ok(TurnOutcome::Interrupted { .. }) => ("interrupted", SpanStatus::Cancelled),
                Err(_) => ("error", SpanStatus::Error),
            };
            root.set("neo.outcome", outcome);
            root.set("neo.tool_calls", tool_calls);
            root.end(status);
        }
        if let Some(runs) = journal {
            let how = match &result {
                Ok(TurnOutcome::Completed { .. }) => RunEnd::Completed,
                Ok(TurnOutcome::Interrupted { .. }) => RunEnd::Cancelled,
                Err(_) => RunEnd::Failed,
            };
            runs.end(&rec.id.0, how).await;
        }

        self.stopped_by = layer.budgets.hit(&rec.id.0);
        // Le titre vient du premier message, comme sur le serveur.
        if rec.title.is_none() && !text.is_empty() && !hidden {
            if let Some(t) = auto_title(&text) {
                if store.set_title(&rec.id, &t).await.is_ok() {
                    self.session.title = Some(t);
                }
            }
        }
        Ok(result)
    }

    /// Le style de ce chat (couleurs selon `opts.color`).
    pub fn style(&self) -> crate::ui::Style {
        crate::ui::Style::new(self.opts.color)
    }

    /// Écrit une ligne déjà habillée sur stderr (sauf en mode silencieux).
    pub fn emit(&self, styled: &str) {
        if !self.opts.quiet {
            put(&self.err, &format!("{styled}\n"));
        }
    }

    /// Écrit une note sur stderr (sauf en mode silencieux).
    pub fn note(&self, text: &str) {
        if !self.opts.quiet {
            put(&self.err, &format!("{text}\n"));
        }
    }
}

/// What happens while the reports of sub-agents are awaited.
pub(crate) enum Waiting<'a> {
    /// Nothing has arrived yet: the wait begins (told again at each turn of it).
    Started,
    /// Where a fan-out run stands.
    Run(&'a serde_json::Value),
}

/// A message of the user side, kept in the session. `hidden`: nobody typed it.
pub(crate) async fn append(
    store: &neo_store::Store,
    id: &SessionId,
    content: String,
    hidden: bool,
) -> Result<i64> {
    let message = NewMessage {
        role: Role::User,
        content,
        tool_calls_json: None,
        tool_call_id: None,
        interrupted: false,
        display_kind: hidden.then(|| "hidden".to_owned()),
    };
    let row = store.append_message(id, message).await.map_err(cli_err)?;
    Ok(row.id)
}

/// Ctrl-C while sub-agents work, or the folder they work in is closed: a fan-out ends with what it has, a delegation just ends.
pub(crate) fn stop_all(layer: &neo_server::methods::SessionLayer, session: &str) {
    if let Some(runs) = layer.fan_out().filter(|f| f.running(session)) {
        for r in runs.list(session) {
            runs.stop(session, r["run_id"].as_str().unwrap_or_default());
        }
    } else if let Some(s) = &layer.subagents {
        s.interrupt_parent(session);
    }
}

async fn new_session(engine: &Engine, opts: &ChatOpts) -> Result<SessionRecord> {
    let model = match &opts.model {
        Some(m) => Some(engine.validate_model(m, opts.profile.as_deref())?),
        None => None,
    };
    engine
        .state
        .sessions
        .new_session(opts.profile.as_deref(), model, opts.cwd.clone())
        .await
        .map_err(|e| CliError(e.message.to_string()))
}

/// Premier Ctrl-C : interrompt le tour ; second : sortie immédiate (code 130).
pub(crate) async fn watch_ctrl_c(cancel: CancellationToken) {
    if tokio::signal::ctrl_c().await.is_err() {
        return;
    }
    cancel.cancel();
    if tokio::signal::ctrl_c().await.is_ok() {
        eprintln!("neo: second interrupt, exiting");
        neo_tools::local::proc::stop_all();
        std::process::exit(130);
    }
}
