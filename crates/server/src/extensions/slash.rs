//! Commandes slash : celles de `<home>/commands/*.md`, puis celles des skills activés (`commands.catalog`,
//! `slash.exec`, `command.dispatch`, et un message qui commence par `/nom`).

use neo_extensions::commands::{self as custom, Command};
use neo_extensions::skills::preprocess::{
    build_invocation, build_stacked, commands, parse_leading, split_stacked, SlashCommand,
};

use super::Extensions;

/// Un message de skill prêt à être soumis comme tour.
pub struct Expansion {
    pub message: String,
    /// Noms des skills chargés ; vide pour une commande personnalisée.
    pub loaded: Vec<String>,
}

impl Extensions {
    /// Le dossier des commandes personnalisées.
    pub fn commands_dir(&self) -> &std::path::Path {
        &self.commands_dir
    }

    /// Les commandes personnalisées, relues à l'instant, et les fichiers refusés avec leur raison.
    pub async fn custom_commands(&self) -> (Vec<Command>, Vec<(String, String)>) {
        let dir = self.commands_dir.clone();
        tokio::task::spawn_blocking(move || custom::load(&dir))
            .await
            .unwrap_or_default()
    }

    /// Les commandes personnalisées, puis celles des skills **activés pour ce profil** (état relu à l'instant).
    /// Une commande personnalisée passe avant le skill du même nom.
    pub async fn slash_commands(&self, profile: &str) -> Vec<SlashCommand> {
        let mut all: Vec<SlashCommand> = self
            .custom_commands()
            .await
            .0
            .into_iter()
            .map(SlashCommand::from)
            .collect();
        if self.skills_enabled {
            self.refresh_overrides().await;
            for c in commands(&self.enabled_now(profile)) {
                if !all.iter().any(|a| a.slug == c.slug) {
                    all.push(c);
                }
            }
        }
        all.sort_by(|a, b| a.slug.cmp(&b.slug));
        all
    }

    /// `text` commence-t-il par une commande personnalisée ? Alors son message.
    /// Par la commande d'un skill activé ? Alors le message de l'invocation
    /// (un ou plusieurs skills empilés + l'instruction) ; l'usage `used` est noté. `None` : ce
    /// n'est pas une commande de skill (le texte reste tel quel).
    pub async fn expand_slash(
        &self,
        profile: &str,
        session_id: &str,
        text: &str,
    ) -> Option<Expansion> {
        custom::called(text)?;
        if let Some(message) = custom::expand(&self.custom_commands().await.0, text) {
            return Some(Expansion {
                message,
                loaded: Vec::new(),
            });
        }
        if !self.skills_enabled {
            return None;
        }
        self.refresh_overrides().await;
        let catalog = std::sync::Arc::new(self.enabled_now(profile));
        let template = self.cfg.template_vars;
        let (text, sid) = (text.to_owned(), session_id.to_owned());
        let c2 = catalog.clone();
        let built = tokio::task::spawn_blocking(move || {
            let cmds = commands(&c2);
            let (first, rest) = parse_leading(&cmds, &text)?;
            let (keys, instruction) = split_stacked(&cmds, first, rest);
            if keys.len() == 1 {
                let meta = c2.get(&keys[0].name)?;
                let m = build_invocation(meta, instruction, Some(&sid), template)?;
                Some(Expansion {
                    message: m,
                    loaded: vec![meta.name.clone()],
                })
            } else {
                let s = build_stacked(&c2, &keys, instruction, Some(&sid), template)?;
                Some(Expansion {
                    message: s.message,
                    loaded: s.loaded,
                })
            }
        })
        .await
        .ok()
        .flatten()?;
        for n in &built.loaded {
            self.record_usage(profile, session_id, n, "used").await;
        }
        Some(built)
    }
}
