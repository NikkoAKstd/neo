//! `neo setup` : la configuration pas à pas (fournisseur, clé d'API, modèle, résumé).
//!
//! L'assistant ne fait que remplir `config.yaml` (providers, models, default_model) et `.env`
//! (la clé, en 0600) avec les mêmes fonctions que le serveur. Rien n'est écrit avant la
//! confirmation finale ; Ctrl-C / Ctrl-D à n'importe quelle question annule sans rien changer.

use std::path::Path;

use neo_core::ApprovalMode;
use std::sync::Arc;

use neo_store::config::{
    mask_secret, read_secret, write_secret, Config, ModelEntry, ProviderEntry, CONFIG_FILE,
};

use crate::render::{put, Sink};
use crate::term::{Input, Pick, Terminal};
use crate::ui::{self, Style};
use crate::{cli_err, CliError, Result};

const STEPS: usize = 5;

/// Un fournisseur proposé à l'étape 1.
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
    /// Nom de la variable de la clé ; vide : pas de clé (serveur local).
    pub key_env: &'static str,
    pub model: &'static str,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "openrouter",
        label: "OpenRouter   (many models, one key)",
        base_url: "https://openrouter.ai/api/v1",
        key_env: "OPEN_ROUTER_KEY",
        model: "openai/gpt-4o-mini",
    },
    Preset {
        id: "openai",
        label: "OpenAI",
        base_url: "https://api.openai.com/v1",
        key_env: "OPENAI_API_KEY",
        model: "gpt-4o-mini",
    },
    Preset {
        id: "groq",
        label: "Groq         (fast open models)",
        base_url: "https://api.groq.com/openai/v1",
        key_env: "GROQ_KEY",
        model: "llama-3.3-70b-versatile",
    },
    Preset {
        id: "litellm",
        label: "LiteLLM      (your own gateway)",
        base_url: "http://127.0.0.1:4000/v1",
        key_env: "LITELLM_API_KEY",
        model: "gpt-4o-mini",
    },
    Preset {
        id: "ollama",
        label: "Ollama       (local, no key)",
        base_url: "http://127.0.0.1:11434/v1",
        key_env: "",
        model: "qwen2.5",
    },
];

/// Les réponses de l'utilisateur, avant écriture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answers {
    /// Nom du provider ET du modèle déclarés (`[a-z0-9][a-z0-9_-]*`).
    pub name: String,
    pub base_url: String,
    pub key_env: String,
    /// La clé saisie ; `None` : on garde celle qui existe déjà (ou il n'y en a pas).
    pub key: Option<String>,
    pub model: String,
}

/// Applique les réponses à une configuration (pure : testable sans disque).
pub fn apply(config: &mut Config, a: &Answers) {
    config.providers.insert(
        a.name.clone(),
        ProviderEntry {
            base_url: a.base_url.clone(),
            api_key_env: a.key_env.clone(),
            ..ProviderEntry::default()
        },
    );
    config.models.insert(
        a.name.clone(),
        ModelEntry {
            provider: a.name.clone(),
            model: a.model.clone(),
            ..ModelEntry::default()
        },
    );
    config.default_model = Some(a.name.clone());
}

fn valid_name(n: &str) -> bool {
    let mut c = n.chars();
    n.len() <= 64
        && c.next()
            .is_some_and(|f| f.is_ascii_lowercase() || f.is_ascii_digit())
        && c.all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '_' || x == '-')
}

fn valid_env_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && n.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn valid_url(u: &str) -> bool {
    (u.starts_with("https://") || u.starts_with("http://")) && !u.contains('@') && !u.contains(' ')
}

struct Wizard {
    term: Arc<dyn Terminal>,
    err: Sink,
    st: Style,
}

/// Fin anticipée (Ctrl-C, Ctrl-D) : rien n'est écrit.
struct Cancelled;

impl Wizard {
    fn say(&self, text: &str) {
        put(&self.err, text);
    }

    /// Pose une question avec une valeur par défaut ; `validate` renvoie le message d'erreur.
    async fn ask(
        &self,
        label: &str,
        default: Option<&str>,
        validate: impl Fn(&str) -> Option<String>,
    ) -> std::result::Result<String, Cancelled> {
        loop {
            let hint = default.map_or(String::new(), |d| {
                format!(" {}", self.st.dim(&format!("[{d}]")))
            });
            let prompt = format!("  {} {label}{hint} ", self.st.accent("?"));
            let line = match self.term.read_line(&prompt, false).await {
                Input::Line(l) => l.trim().to_owned(),
                _ => return Err(Cancelled),
            };
            let value = if line.is_empty() {
                default.unwrap_or("").to_owned()
            } else {
                line
            };
            match validate(&value) {
                None => return Ok(value),
                Some(msg) => self.say(&ui::fail(self.st, &msg)),
            }
        }
    }

    async fn confirm(&self, label: &str, default: bool) -> std::result::Result<bool, Cancelled> {
        let d = if default { "Y/n" } else { "y/N" };
        loop {
            let prompt = format!(
                "  {} {label} {} ",
                self.st.accent("?"),
                self.st.dim(&format!("[{d}]"))
            );
            match self.term.read_line(&prompt, false).await {
                Input::Line(l) => match l.trim().to_ascii_lowercase().as_str() {
                    "" => return Ok(default),
                    "y" | "yes" | "o" | "oui" => return Ok(true),
                    "n" | "no" | "non" => return Ok(false),
                    _ => self.say(&ui::fail(self.st, "answer y or n")),
                },
                _ => return Err(Cancelled),
            }
        }
    }

    /// Un menu numéroté ; rend l'indice choisi.
    async fn choose(
        &self,
        options: &[String],
        default: usize,
    ) -> std::result::Result<usize, Cancelled> {
        match self.term.select(options, default, self.st).await {
            Pick::Chosen(i) => return Ok(i),
            Pick::Cancelled => return Err(Cancelled),
            Pick::Unsupported => {}
        }
        for (i, o) in options.iter().enumerate() {
            self.say(&format!(
                "    {} {o}\n",
                self.st.accent(&format!("{})", i + 1))
            ));
        }
        let n = options.len();
        let default_text = (default + 1).to_string();
        let pick = self
            .ask("Your choice", Some(&default_text), |v| {
                match v.parse::<usize>() {
                    Ok(i) if (1..=n).contains(&i) => None,
                    _ => Some(format!("enter a number between 1 and {n}")),
                }
            })
            .await?;
        Ok(pick.parse::<usize>().unwrap_or(default + 1) - 1)
    }
}

/// Au premier lancement : propose l'assistant (Entrée l'accepte), sans jamais bloquer le chat.
pub async fn offer(home: &Path, term: Arc<dyn Terminal>, err: Sink) -> Result<()> {
    let st = Style::new(ui::color_wanted());
    put(
        &err,
        &format!("\n{}\n", ui::logo(st, env!("CARGO_PKG_VERSION"))),
    );
    put(
        &err,
        &format!("  {}\n", st.bold("First launch: no configuration yet.")),
    );
    let w = Wizard { term, err, st };
    match w.confirm("Run the guided setup now?", true).await {
        Ok(true) => {
            run(home, w.term.clone(), w.err.clone()).await?;
        }
        Ok(false) => w.say(&format!(
            "  {}\n",
            st.dim("Skipped. Run `neo setup` any time.")
        )),
        Err(Cancelled) => {}
    }
    Ok(())
}

/// Le point d'entrée de `neo setup`.
pub async fn run(home: &Path, term: Arc<dyn Terminal>, err: Sink) -> Result<u8> {
    if !term.interactive() {
        return Err(CliError(
            "setup needs a terminal (edit config.yaml and .env by hand otherwise; see `neo config path`)"
                .into(),
        ));
    }
    let w = Wizard {
        term,
        err,
        st: Style::new(ui::color_wanted()),
    };
    match run_steps(&w, home).await {
        Ok(done) => Ok(if done { 0 } else { 1 }),
        Err(Cancelled) => {
            w.say(&format!(
                "\n{}",
                ui::warn(w.st, "setup cancelled, nothing was written")
            ));
            Ok(1)
        }
    }
}

async fn run_steps(w: &Wizard, home: &Path) -> std::result::Result<bool, Cancelled> {
    let st = w.st;
    let mut config = match Config::load(home) {
        Ok(c) => c,
        Err(e) => {
            w.say(&ui::fail(st, &format!("config.yaml is invalid: {e}")));
            w.say("  fix it (or move it aside) and run `neo setup` again.\n");
            return Ok(false);
        }
    };
    let existing = home.join(CONFIG_FILE).exists();

    w.say(&format!("\n{}\n", ui::logo(st, env!("CARGO_PKG_VERSION"))));
    w.say(&format!(
        "  {}\n  {}\n",
        st.bold(&format!(
            "Welcome. {STEPS} short steps, nothing is written until the end."
        )),
        st.dim(&format!("Home: {}  ·  Ctrl-C cancels", home.display()))
    ));
    if existing {
        w.say(&ui::warn(
            st,
            "a config.yaml already exists: it is kept, only the model entries below are added or replaced",
        ));
    }

    // 1. Fournisseur.
    w.say(&ui::step_header(st, 1, STEPS, "Provider"));
    w.say(&format!("  {}\n", st.dim("Where do the models come from?")));
    let mut options: Vec<String> = PRESETS.iter().map(|p| p.label.to_owned()).collect();
    options.push("Custom      (any OpenAI-compatible endpoint)".to_owned());
    let idx = w.choose(&options, 0).await?;
    let (name, base_url, key_env, default_model) = if let Some(p) = PRESETS.get(idx) {
        // Un service hébergé a une adresse fixe ; une passerelle ou un serveur local, la vôtre.
        let base_url = if p.base_url.starts_with("http://") {
            if p.id == "litellm" {
                w.say(&format!(
                    "  {}\n",
                    st.dim("Signing in through an identity provider (OAuth)? See `providers.*.oauth` in docs/config.md.")
                ));
            }
            w.ask("Base URL", Some(p.base_url), |v| {
                (!valid_url(v))
                    .then(|| "must start with http:// or https://, no credentials".into())
            })
            .await?
        } else {
            p.base_url.to_owned()
        };
        (p.id.to_owned(), base_url, p.key_env.to_owned(), p.model)
    } else {
        let name = w
            .ask("Short name (lowercase)", Some("custom"), |v| {
                (!valid_name(v)).then(|| "use a-z, 0-9, - and _ (max 64)".to_owned())
            })
            .await?;
        let url = w
            .ask("Base URL (https://…/v1)", None, |v| {
                (!valid_url(v))
                    .then(|| "must start with http:// or https://, no credentials".into())
            })
            .await?;
        let env = w
            .ask(
                "Variable holding the API key (empty: no key)",
                Some(""),
                |v| (!v.is_empty() && !valid_env_name(v)).then(|| "use A-Z, 0-9 and _".to_owned()),
            )
            .await?;
        (name, url, env, "")
    };
    w.say(&ui::ok(
        st,
        &format!("provider {} → {base_url}", st.bold(&name)),
    ));

    // 2. Clé d'API.
    w.say(&ui::step_header(st, 2, STEPS, "API key"));
    let mut key: Option<String> = None;
    if key_env.is_empty() {
        w.say(&ui::ok(st, "no key needed for this provider"));
    } else {
        let current = read_secret(home, &key_env).filter(|k| !k.trim().is_empty());
        let keep = match &current {
            Some(k) => {
                w.say(&ui::ok(
                    st,
                    &format!("{key_env} is already set ({})", mask_secret(k)),
                ));
                w.confirm("Keep it?", true).await?
            }
            None => false,
        };
        if !keep {
            w.say(&format!(
                "  {}\n",
                st.dim(&format!(
                    "Stored in {}/.env (mode 0600), as {key_env}.",
                    home.display()
                ))
            ));
            loop {
                let prompt = format!("  {} API key (hidden, empty to skip) ", st.accent("?"));
                match w.term.read_secret(&prompt).await {
                    Input::Line(l) if l.trim().is_empty() => {
                        w.say(&ui::warn(
                            st,
                            &format!("skipped: export {key_env} or add it to .env before chatting"),
                        ));
                        break;
                    }
                    Input::Line(l) if l.contains(['\n', '\r']) => {}
                    Input::Line(l) => {
                        key = Some(l.trim().to_owned());
                        break;
                    }
                    _ => return Err(Cancelled),
                }
            }
        }
    }

    // 3. Modèle.
    w.say(&ui::step_header(st, 3, STEPS, "Model"));
    w.say(&format!(
        "  {}\n",
        st.dim("The id the provider expects, e.g. openai/gpt-4o-mini. Used for new sessions.")
    ));
    let default = (!default_model.is_empty()).then_some(default_model);
    let model = w
        .ask("Model", default, |v| {
            (v.is_empty() || v.contains(char::is_whitespace))
                .then(|| "a model id, without spaces".to_owned())
        })
        .await?;

    // 4. Réglages optionnels (refusés par défaut : le reste de config.yaml est gardé tel quel).
    w.say(&ui::step_header(st, 4, STEPS, "Options"));
    let mut extra: Vec<String> = Vec::new();
    if w.confirm("Adjust approvals, tools and skills now?", false)
        .await?
    {
        let modes = [
            "manual  (a card for every risky action)".to_owned(),
            "smart   (safe actions pass alone, a card for the rest)".to_owned(),
        ];
        let cur = usize::from(matches!(config.approvals.mode, ApprovalMode::Smart));
        config.approvals.mode = if w.choose(&modes, cur).await? == 1 {
            ApprovalMode::Smart
        } else {
            ApprovalMode::Manual
        };
        config.tools.enabled = w
            .confirm(
                "Enable the tool daemon (files, shell, code)?",
                config.tools.enabled,
            )
            .await?;
        config.tools.envs = w
            .confirm(
                "Python/Node environments per profile and project (pip, npm)?",
                config.tools.envs,
            )
            .await?;
        config.skills.agent_create = w
            .confirm(
                "Let the agent create and refine its own skills?",
                config.skills.agent_create,
            )
            .await?;
        extra.push(format!("approvals  {:?}", config.approvals.mode));
        extra.push(format!(
            "tools      enabled={} envs={}",
            config.tools.enabled, config.tools.envs
        ));
        extra.push(format!(
            "skills     agent_create={}",
            config.skills.agent_create
        ));
        w.say(&format!(
            "  {}\n",
            st.dim("More: `neo config set <key> <value>` (any key), `neo plugins`, MCP servers under `mcp` in config.yaml.")
        ));
    }

    // 5. Résumé et écriture.
    w.say(&ui::step_header(st, 5, STEPS, "Review"));
    let answers = Answers {
        name: name.clone(),
        base_url,
        key_env: key_env.clone(),
        key,
        model,
    };
    let key_line = match (&answers.key, key_env.is_empty()) {
        (_, true) => "none".to_owned(),
        (Some(k), _) => format!("{key_env} = {} (new)", mask_secret(k)),
        (None, _) => format!("{key_env} (unchanged)"),
    };
    let mut lines = vec![
        format!("provider  {}  {}", answers.name, answers.base_url),
        format!("model     {}  →  {}", answers.name, answers.model),
        format!("api key   {key_line}"),
        format!("default   {}", answers.name),
    ];
    lines.extend(extra);
    w.say(&ui::boxed(st, "Summary", &lines));
    if !w.confirm("Write this configuration?", true).await? {
        w.say(&ui::warn(st, "nothing written"));
        return Ok(false);
    }
    match save(home, &mut config, &answers) {
        Ok(()) => {
            w.say(&ui::ok(
                st,
                &format!("wrote {}", home.join(CONFIG_FILE).display()),
            ));
            if answers.key.is_some() {
                w.say(&ui::ok(
                    st,
                    &format!("wrote {key_env} in {}", home.join(".env").display()),
                ));
            }
            w.say(&format!(
                "\n  {} run {} to start chatting, or {} to review.\n\n",
                st.bold("Ready:"),
                st.accent("neo"),
                st.accent("neo config show")
            ));
            Ok(true)
        }
        Err(e) => {
            w.say(&ui::fail(st, &format!("could not save: {e}")));
            Ok(false)
        }
    }
}

fn save(home: &Path, config: &mut Config, a: &Answers) -> Result<()> {
    apply(config, a);
    // Valide d'abord (config.save_atomic le fait aussi) : on n'écrit pas la clé si la config est refusée.
    config.save_atomic(home).map_err(cli_err)?;
    if let Some(k) = &a.key {
        write_secret(home, &a.key_env, k).map_err(cli_err)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_declares_provider_model_and_default() {
        let mut c = Config::default();
        let p = PRESETS[2];
        apply(
            &mut c,
            &Answers {
                name: p.id.into(),
                base_url: p.base_url.into(),
                key_env: p.key_env.into(),
                key: None,
                model: p.model.into(),
            },
        );
        assert_eq!(c.default_model.as_deref(), Some("groq"));
        assert_eq!(c.providers["groq"].api_key_env, "GROQ_KEY");
        assert_eq!(c.models["groq"].provider, "groq");
        assert!(c.resolve_model(None).is_ok());
    }

    #[test]
    fn presets_are_valid_config() {
        for p in PRESETS {
            let mut c = Config::default();
            apply(
                &mut c,
                &Answers {
                    name: p.id.into(),
                    base_url: p.base_url.into(),
                    key_env: p.key_env.into(),
                    key: None,
                    model: p.model.into(),
                },
            );
            let dir = tempfile::tempdir().unwrap();
            c.save_atomic(dir.path())
                .unwrap_or_else(|e| panic!("{}: {e}", p.id));
        }
    }

    #[test]
    fn validators() {
        assert!(
            valid_name("my-llm_2") && !valid_name("My") && !valid_name("-x") && !valid_name("")
        );
        assert!(valid_env_name("GROQ_KEY") && !valid_env_name("groq") && !valid_env_name(""));
        assert!(
            valid_url("http://127.0.0.1:1/v1")
                && !valid_url("ftp://x")
                && !valid_url("https://u:p@h")
        );
    }
}
