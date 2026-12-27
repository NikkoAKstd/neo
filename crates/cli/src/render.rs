//! Les événements du noyau (`AgentEvent`) rendus dans le terminal : le texte de la réponse sur
//! stdout (au fil de l'eau, donc `neo -q … | cmd` ne reçoit que la réponse), tout le reste
//! (outils, notes, erreurs) sur stderr.

use std::io::Write;
use std::sync::{Arc, Mutex};

use neo_core::AgentEvent;
use serde_json::Value;

use crate::markdown::Markdown;
use crate::ui::Style;
use crate::util::{one_line, truncate};

/// Une sortie partagée (stdout, stderr, ou un tampon de test).
pub type Sink = Arc<Mutex<Box<dyn Write + Send>>>;

pub fn sink(w: impl Write + Send + 'static) -> Sink {
    Arc::new(Mutex::new(Box::new(w)))
}

pub fn stdout_sink() -> Sink {
    sink(std::io::stdout())
}

pub fn stderr_sink() -> Sink {
    sink(std::io::stderr())
}

/// Écrit et vide (la réponse doit apparaître au fil de l'eau).
pub fn put(s: &Sink, text: &str) {
    let mut g = s.lock().unwrap_or_else(|p| p.into_inner());
    let _ = g.write_all(text.as_bytes());
    let _ = g.flush();
}

/// Ce que le rendu a observé pendant un tour.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Seen {
    pub error: Option<String>,
    pub interrupted: bool,
    pub usage: Option<(u32, u32)>,
}

pub struct Renderer {
    out: Sink,
    err: Sink,
    quiet: bool,
    reasoning: bool,
    color: bool,
    /// Du texte de réponse a été écrit sur stdout sans retour à la ligne final.
    line_open: bool,
    streamed: bool,
    seen: Seen,
    /// La ligne d'attente ; `None` hors terminal ou en mode silencieux.
    ticker: Option<crate::status::Ticker>,
    /// La mise en forme de la réponse ; `None` : texte brut (pipe, fichier, `NO_COLOR`).
    markdown: Option<Markdown>,
}

impl Renderer {
    pub fn new(out: Sink, err: Sink, quiet: bool, reasoning: bool, color: bool) -> Renderer {
        Renderer {
            out,
            err,
            quiet,
            reasoning,
            color,
            line_open: false,
            streamed: false,
            seen: Seen::default(),
            ticker: None,
            markdown: None,
        }
    }

    /// Montre une ligne d'attente tant que rien ne s'affiche (seulement sur un vrai terminal).
    pub fn with_waiting_line(mut self) -> Renderer {
        if self.color && !self.quiet {
            let t = crate::status::Ticker::start();
            t.show("thinking");
            self.ticker = Some(t);
        }
        self
    }

    /// Met la réponse en forme (titres, gras, code, tableaux) pour un terminal de `width` colonnes.
    pub fn with_markdown(mut self, width: usize) -> Renderer {
        self.markdown = Some(Markdown::new(self.style(), width));
        self
    }

    /// Un morceau de la réponse sur stdout.
    fn answer(&mut self, text: &str) {
        let shown = match &mut self.markdown {
            Some(md) => md.push(text),
            None => text.to_owned(),
        };
        if !shown.is_empty() {
            self.line_open = !shown.ends_with('\n');
            put(&self.out, &shown);
        }
    }

    fn waiting(&self, label: &str) {
        if let Some(t) = self.ticker.as_ref().filter(|_| !self.line_open) {
            t.show(label);
        }
    }

    pub fn seen(&self) -> &Seen {
        &self.seen
    }

    fn style(&self) -> Style {
        Style::new(self.color)
    }

    fn dim(&self, s: &str) -> String {
        if self.color {
            format!("\x1b[2m{s}\x1b[0m")
        } else {
            s.to_owned()
        }
    }

    /// Ferme la ligne de réponse en cours avant d'écrire autre chose.
    fn break_line(&mut self) {
        // Ce que la mise en forme retenait (la fin d'un tableau, une étoile seule) sort d'abord.
        if let Some(rest) = self.markdown.as_mut().map(Markdown::finish) {
            if !rest.is_empty() {
                put(&self.out, &rest);
                self.line_open = !rest.ends_with('\n');
            }
        }
        if self.line_open {
            put(&self.out, "\n");
            self.line_open = false;
        }
    }

    fn note(&mut self, text: &str) {
        let line = self.dim(text);
        self.line(&line);
    }

    /// Une ligne déjà habillée sur stderr (sauf en mode silencieux).
    fn line(&mut self, styled: &str) {
        if self.quiet {
            return;
        }
        self.break_line();
        put(&self.err, &format!("{styled}\n"));
    }

    pub fn handle(&mut self, ev: AgentEvent) {
        // Ce qui n'écrit rien laisse la ligne d'attente en place.
        let silent = match &ev {
            AgentEvent::MessageStart
            | AgentEvent::ToolGenerating { .. }
            | AgentEvent::ToolProgress { .. } => true,
            AgentEvent::MessageDelta(t) => t.is_empty(),
            AgentEvent::ReasoningDelta(_) => !self.reasoning || self.quiet,
            _ => false,
        };
        if self.ticker.is_some() && !silent {
            crate::status::clear();
        }
        match ev {
            AgentEvent::MessageStart => {}
            AgentEvent::MessageDelta(t) => {
                if t.is_empty() {
                    return;
                }
                self.streamed = true;
                self.answer(&t);
            }
            AgentEvent::ReasoningDelta(t) => {
                if self.reasoning && !self.quiet {
                    put(&self.err, &self.dim(&t));
                }
            }
            AgentEvent::ToolGenerating { .. } => {}
            AgentEvent::ToolStart { name, args, .. } => {
                let st = self.style();
                self.line(&format!(
                    "{} {} {}",
                    st.accent(st.g_tool()),
                    st.bold(&name),
                    st.dim(&summarize_args(&args))
                ));
                self.waiting(&format!("running {name}"));
            }
            AgentEvent::ToolProgress { .. } => {}
            AgentEvent::ToolComplete {
                name,
                duration_s,
                result,
                error,
                ..
            } => {
                let st = self.style();
                if error {
                    let why = truncate(&one_line(&result), 120);
                    self.line(&format!(
                        "  {} {name} {}: {why}",
                        st.red(st.g_fail()),
                        st.dim(&format!("({duration_s:.1}s)"))
                    ));
                } else {
                    self.line(&format!(
                        "  {} {name} {}",
                        st.green(st.g_ok()),
                        st.dim(&format!("({duration_s:.1}s)"))
                    ));
                }
                self.waiting("thinking");
            }
            AgentEvent::MessageComplete { text, usage, cut } => {
                // Une réponse non diffusée (rare) s'affiche ici d'un bloc.
                if !self.streamed && !text.is_empty() {
                    self.answer(&text);
                }
                self.break_line();
                self.streamed = false;
                self.seen.usage = usage;
                if cut {
                    self.note("… incomplete reply: the model reached its output limit (say \"continue\" for the rest)");
                }
            }
            AgentEvent::RateLimited {
                retry_in_s,
                attempt,
                max,
                reason,
            } => self.note(&format!(
                "… {}: retrying in {retry_in_s} s ({attempt}/{max})",
                neo_core::retry_cause(&reason)
            )),
            AgentEvent::Compacting => {
                self.note("… compressing the context");
                self.waiting("compressing");
            }
            AgentEvent::Compacted {
                removed,
                before_tokens,
                after_tokens,
            } => self.note(&format!(
                "… context compressed ({removed} messages, ~{before_tokens} → ~{after_tokens} tokens)"
            )),
            AgentEvent::CompactionFailed => self.note("… compression failed, continuing"),
            AgentEvent::ModelFallback { from, to, reason } => {
                self.note(&format!("… {from} failed ({reason}), using {to}"));
            }
            AgentEvent::Routed {
                tier,
                effort,
                model,
                fallback,
            } => {
                let fb = if fallback.is_some() { " (fallback)" } else { "" };
                self.note(&match effort {
                    Some(e) => format!("… {tier}{fb} · effort {e} → {model}"),
                    None => format!("… {tier}{fb} → {model}"),
                })
            }
            AgentEvent::Interrupted => {
                self.seen.interrupted = true;
                self.break_line();
                put(&self.err, &format!("{}\n", self.dim("[interrupted]")));
            }
            AgentEvent::Error(e) => {
                self.break_line();
                put(&self.err, &format!("{}\n", self.style().red(&format!("error: {e}"))));
                self.seen.error = Some(e);
            }
        }
    }

    /// Fin du tour : plus de ligne ouverte.
    pub fn finish(&mut self) {
        self.ticker = None;
        self.break_line();
    }
}

/// Les arguments d'un appel d'outil, sur une ligne : la valeur « parlante » d'abord.
pub fn summarize_args(args: &Value) -> String {
    const PREFERRED: [&str; 7] = ["command", "path", "url", "query", "name", "code", "pattern"];
    let text = match args {
        Value::Object(m) => {
            let hit = PREFERRED
                .iter()
                .find_map(|k| m.get(*k).and_then(Value::as_str))
                .or_else(|| m.values().find_map(Value::as_str));
            match hit {
                Some(s) => s.to_owned(),
                None => args.to_string(),
            }
        }
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    truncate(&one_line(&text), 100)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);
    impl Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn answer(markdown: bool, parts: &[&str]) -> String {
        let buf = Buf::default();
        let mut r = Renderer::new(sink(buf.clone()), sink(std::io::sink()), true, false, true);
        if markdown {
            r = r.with_markdown(80);
        }
        for p in parts {
            r.handle(AgentEvent::MessageDelta((*p).to_owned()));
        }
        r.handle(AgentEvent::MessageComplete {
            text: parts.concat(),
            usage: None,
            cut: false,
        });
        r.finish();
        let bytes = buf.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn the_answer_is_formatted_for_a_terminal_only() {
        let src = ["# Ti", "tre\n| a | b |\n|---|---|\n| 1 | 2 |"];
        assert_eq!(answer(false, &src), format!("{}\n", src.concat()));
        let shown = answer(true, &src);
        assert!(!shown.contains('#') && !shown.contains("|---|"), "{shown}");
        assert!(shown.contains("┼") && shown.ends_with("2\n"), "{shown:?}");
    }

    #[test]
    fn args_summary_prefers_the_meaningful_field() {
        assert_eq!(
            summarize_args(&json!({"timeout": 5, "command": "ls  -la\n/tmp"})),
            "ls -la /tmp"
        );
        assert_eq!(summarize_args(&json!({"n": 3})), r#"{"n":3}"#);
        assert_eq!(summarize_args(&json!("x")), "x");
        assert!(summarize_args(&json!({"command": "x".repeat(500)})).ends_with('…'));
    }
}
