//! L'essai réel (`neo doctor --live`, « Essayer mes comptes » du Docteur) : ce que le diagnostic ne peut pas savoir sans
//! se servir des accès. Chaque modèle reçoit une question d'une ligne, chaque agenda est lu, la voix dit une phrase et
//! se réécoute.
//!
//! Rien ne part tout seul : la personne le demande, essai par essai ([`run`]), d'après la liste de [`plan`]. Rien n'est
//! écrit chez personne, et ce que coûtent les modèles compte dans les dépenses. Une image ou une vidéo d'essai coûterait
//! plus qu'elle n'apprend : elles sont citées comme non essayées.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use neo_store::config::Config;
use neo_store::Spent;
use serde::Serialize;

use crate::app::AppState;
use crate::code::forge::Forge;

/// Un modèle local peut avoir à se charger avant de répondre.
const MODEL_FOR: Duration = Duration::from_secs(120);
const ACCOUNT_FOR: Duration = Duration::from_secs(60);
/// La phrase dite puis réécoutée.
const PHRASE: &str = "Bonjour, ceci est un essai de la voix.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    /// `model:<alias>`, `forge:github`, `calendar:<id>`, `mail`, `voice`.
    pub id: String,
    pub kind: &'static str,
    pub name: String,
}

fn item(kind: &'static str, key: &str, name: &str) -> Item {
    Item {
        id: match key {
            "" => kind.to_owned(),
            k => format!("{kind}:{k}"),
        },
        kind,
        name: name.to_owned(),
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Plan {
    pub items: Vec<Item>,
    /// Déclarés, mais pas essayés : `image`, `video`, `engine` (un harnais externe).
    pub skipped: Vec<Item>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    pub id: String,
    pub kind: &'static str,
    /// `ok`, `warn`, `fail`.
    pub level: &'static str,
    pub text: String,
    /// Ce que l'essai a coûté ; `None` : inconnu (pas de prix) ou sans objet.
    pub usd: Option<f64>,
}

/// Les modèles à essayer, et ceux qui ne le seront pas.
fn models(cfg: &Config) -> Plan {
    let r = &cfg.routing;
    let named = |a: &Option<String>, m: &str| a.as_deref() == Some(m);
    let mut plan = Plan::default();
    for alias in cfg.effective_models().keys() {
        let voice = named(&r.voice, alias) || named(&r.speech, alias);
        // Le routage automatique n'est pas un modèle : ceux qu'il choisit sont dans la liste.
        if voice || cfg.concrete_model(alias) != alias {
            continue;
        }
        let why = if named(&r.image, alias) {
            Some("image")
        } else if named(&r.video, alias) {
            Some("video")
        } else {
            cfg.is_engine_model(alias).then_some("engine")
        };
        match why {
            Some(w) => plan.skipped.push(item(w, alias, alias)),
            None => plan.items.push(item("model", alias, alias)),
        }
    }
    plan
}

/// Ce que l'essai ferait, sans rien appeler (un accès expiré à GitHub ou GitLab est seulement renouvelé). `login` : la
/// personne dont on essaie l'accès aux dépôts ; `None` au terminal du serveur.
pub async fn plan(app: &AppState, login: Option<&str>) -> Plan {
    let cfg = app.models.config();
    let mut plan = models(&cfg);
    if let Some(code) = app.sessions.code.get() {
        for f in code.reachable(login).await {
            plan.items.push(item("forge", f.as_str(), f.label()));
        }
    }
    let day = app.oracle.sources().await;
    for c in &day.calendars {
        plan.items.push(item("calendar", &c.id, &c.name));
    }
    if let Some(m) = &day.mail {
        plan.items.push(item("mail", "", &m.user));
    }
    if cfg.routing.voice.is_some() || cfg.routing.speech.is_some() {
        plan.items.push(item("voice", "", "voice"));
    }
    plan
}

fn seconds(d: Duration) -> String {
    format!("{:.1} s", d.as_secs_f64())
}

type Said = (&'static str, String);

/// Un essai de la liste ; `None` : il n'en fait pas (ou plus) partie.
pub async fn run(app: &AppState, login: Option<&str>, id: &str) -> Option<Outcome> {
    let it = plan(app, login)
        .await
        .items
        .into_iter()
        .find(|i| i.id == id)?;
    let mut usd = None;
    let limit = if it.kind == "model" {
        MODEL_FOR
    } else {
        ACCOUNT_FOR
    };
    let tried = async {
        let key = id.split_once(':').map_or("", |(_, k)| k);
        match it.kind {
            "model" => {
                let (said, cost) = model(app, key).await?;
                usd = cost;
                Ok(said)
            }
            "forge" => {
                let forge = Forge::parse(key).ok_or("unknown forge")?;
                let code = app.sessions.code.get().ok_or("the code mode is off")?;
                let (who, repos) = code.try_access(login, forge).await?;
                let text = format!("signed in as {who}, repositories: {repos}");
                Ok((if repos == 0 { "warn" } else { "ok" }, text))
            }
            "calendar" => {
                let n = app.oracle.try_calendar(key).await?;
                Ok(("ok", format!("appointments in the next 7 days: {n}")))
            }
            "mail" => {
                let n = app.oracle.try_mail().await?;
                Ok(("ok", format!("unread messages since yesterday: {n}")))
            }
            _ => voice(app).await,
        }
    };
    let done: Result<Said, String> = match tokio::time::timeout(limit, tried).await {
        Ok(r) => r,
        Err(_) => Err(format!("no answer in {} s", limit.as_secs())),
    };
    let (level, text) = done.unwrap_or_else(|why| ("fail", why));
    Some(Outcome {
        text: format!("{}: {text}", it.name),
        id: it.id,
        kind: it.kind,
        level,
        usd,
    })
}

async fn model(app: &AppState, alias: &str) -> Result<(Said, Option<f64>), String> {
    let p = app.sessions.agent.probe(alias).await?;
    let spent = Spent {
        input: p.prompt.into(),
        output: p.completion.into(),
        cached: p.cached.into(),
        cost_nusd: p.cost_nusd,
    };
    let mut usd = None;
    if spent.tokens() > 0 || p.cost_nusd > 0 {
        let cfg = app.models.config();
        usd = neo_store::ledger_usd(cfg.model_price(alias), &spent);
        let _ = app.sessions.store.ledger_add("default", alias, spent).await;
    }
    let t = seconds(p.elapsed);
    let said = match p.called {
        true => ("ok", format!("answers and calls tools ({t})")),
        false => (
            "warn",
            format!("answers, but did not call the tool it was asked to ({t})"),
        ),
    };
    Ok((said, usd))
}

/// Dit [`PHRASE`] puis la réécoute ; avec un seul des deux sens, l'essaie seul (une seconde de silence pour l'écoute).
async fn voice(app: &AppState) -> Result<Said, String> {
    use crate::rest::audio::{hear, say};
    let routing = app.models.config().routing.clone();
    let started = Instant::now();
    if routing.speech.is_none() {
        let (_, by) = hear(app, &silence(), "audio/wav").await?;
        let t = seconds(started.elapsed());
        return Ok(("ok", format!("{by} listens ({t}); no model speaks")));
    }
    let (audio, by) = say(app, PHRASE).await?;
    if routing.voice.is_none() {
        let t = seconds(started.elapsed());
        return Ok(("ok", format!("{by} speaks ({t}); no model listens")));
    }
    let (heard, _) = hear(app, &audio, crate::rest::audio::SPOKEN_AS).await?;
    let t = seconds(started.elapsed());
    if alike(PHRASE, &heard) {
        return Ok(("ok", format!("says a sentence and understands it ({t})")));
    }
    let heard: String = heard.chars().take(80).collect();
    Ok(("warn", format!("said \"{PHRASE}\", heard \"{heard}\"")))
}

fn words(s: &str) -> BTreeSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2)
        .map(str::to_lowercase)
        .collect()
}

/// La moitié des mots suffit : une transcription n'est jamais exacte.
fn alike(said: &str, heard: &str) -> bool {
    let (said, heard) = (words(said), words(heard));
    said.intersection(&heard).count() * 2 >= said.len()
}

/// Une seconde de silence, en WAV (16 kHz, 16 bits, mono).
fn silence() -> Vec<u8> {
    const RATE: u32 = 16_000;
    let data = RATE * 2;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    b.resize(44 + data as usize, 0);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_of_the_words_is_understood() {
        assert!(alike(PHRASE, "bonjour ceci est un essai de la voie"));
        assert!(alike(PHRASE, "Bonjour. Ceci, un essai !"));
        assert!(!alike(PHRASE, "Sous-titres réalisés par la communauté"));
        assert!(!alike(PHRASE, ""));
        assert_eq!(silence().len(), 32_044);
    }
}
