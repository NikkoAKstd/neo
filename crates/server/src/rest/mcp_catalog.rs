//! Catalogue intégré de serveurs MCP : des connecteurs distants (https) connus, installables
//! en un clic depuis les Réglages. Une entrée n'est qu'un modèle d'entrée `mcp_servers` ;
//! l'installation passe par les mêmes contrôles qu'un ajout manuel (`validate_mcp_server`),
//! l'audit et le rechargement à chaud. Aucun programme local n'est lancé : tout est `url`.
//!
//! `icon` est une clé du jeu d'icônes de la WebUI (`web/src/lib/mcpIcons.ts`) ; une clé
//! inconnue s'affiche en pastille avec l'initiale du nom.

use serde_json::{json, Value};

/// Authentification d'un serveur du catalogue.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Auth {
    /// Aucune.
    None,
    /// OAuth (le bouton « Autoriser » de l'écran des connecteurs).
    Oauth,
    /// Jeton porté par l'en-tête `Authorization: Bearer ${VAR}` ; `VAR` vit dans le `.env` du serveur.
    Token(&'static str),
}

pub(crate) struct Entry {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub category: &'static str,
    pub icon: &'static str,
    pub url: &'static str,
    pub auth: Auth,
    pub docs: &'static str,
}

/// Une ligne du catalogue : un argument par colonne, pour que la table ci-dessous reste lisible.
#[allow(clippy::too_many_arguments)]
const fn e(
    name: &'static str,
    title: &'static str,
    description: &'static str,
    category: &'static str,
    icon: &'static str,
    url: &'static str,
    auth: Auth,
    docs: &'static str,
) -> Entry {
    Entry {
        name,
        title,
        description,
        category,
        icon,
        url,
        auth,
        docs,
    }
}

use Auth::{None as Open, Oauth, Token};

pub(crate) static ENTRIES: &[Entry] = &[
    e("gmail", "Gmail", "Lire, rechercher et rédiger des e-mails.", "communication", "gmail", "https://gmailmcp.googleapis.com/mcp/v1", Oauth, "https://developers.google.com/workspace"),
    e("google-calendar", "Google Agenda", "Consulter et créer des événements.", "productivite", "googlecalendar", "https://calendarmcp.googleapis.com/mcp/v1", Oauth, "https://developers.google.com/workspace"),
    e("google-drive", "Google Drive", "Chercher et lire des fichiers et documents.", "productivite", "googledrive", "https://drivemcp.googleapis.com/mcp/v1", Oauth, "https://developers.google.com/workspace"),
    e("slack", "Slack", "Lire les canaux, chercher et envoyer des messages.", "communication", "slack", "https://mcp.slack.com/mcp", Oauth, "https://docs.slack.dev"),
    e("notion", "Notion", "Pages, bases de données et recherche dans l'espace de travail.", "productivite", "notion", "https://mcp.notion.com/mcp", Oauth, "https://developers.notion.com/docs/mcp"),
    e("linear", "Linear", "Tickets, projets et cycles.", "gestion", "linear", "https://mcp.linear.app/mcp", Oauth, "https://linear.app/docs/mcp"),
    e("atlassian", "Atlassian (Jira, Confluence)", "Tickets Jira et pages Confluence.", "gestion", "atlassian", "https://mcp.atlassian.com/v1/sse", Oauth, "https://www.atlassian.com/platform/remote-mcp-server"),
    e("asana", "Asana", "Tâches, projets et objectifs.", "gestion", "asana", "https://mcp.asana.com/sse", Oauth, "https://developers.asana.com/docs/using-asanas-mcp-server"),
    e("github", "GitHub", "Dépôts, issues, pull requests et code. Jeton d'accès personnel requis.", "developpement", "github", "https://api.githubcopilot.com/mcp/", Token("GITHUB_TOKEN"), "https://github.com/github/github-mcp-server"),
    e("sentry", "Sentry", "Erreurs, traces et releases.", "developpement", "sentry", "https://mcp.sentry.dev/mcp", Oauth, "https://docs.sentry.io/product/sentry-mcp/"),
    e("supabase", "Supabase", "Bases de données, migrations et fonctions edge.", "developpement", "supabase", "https://mcp.supabase.com/mcp", Oauth, "https://supabase.com/docs/guides/getting-started/mcp"),
    e("render", "Render", "Services, déploiements, journaux et bases.", "developpement", "render", "https://mcp.render.com/mcp", Token("RENDER_API_KEY"), "https://render.com/docs/mcp-server"),
    e("cloudflare", "Cloudflare", "Documentation et gestion des ressources Cloudflare.", "developpement", "cloudflare", "https://docs.mcp.cloudflare.com/mcp", Open, "https://developers.cloudflare.com/agents/model-context-protocol/mcp-servers-for-cloudflare/"),
    e("context7", "Context7", "Documentation à jour des bibliothèques, directement dans le contexte.", "developpement", "context7", "https://mcp.context7.com/mcp", Open, "https://context7.com"),
    e("huggingface", "Hugging Face", "Modèles, jeux de données, Spaces et papiers.", "developpement", "huggingface", "https://huggingface.co/mcp", Open, "https://huggingface.co/settings/mcp"),
    e("figma", "Figma", "Lire les maquettes et leurs composants.", "design", "figma", "https://mcp.figma.com/mcp", Oauth, "https://help.figma.com/hc/en-us/articles/32132100833559"),
    e("drawio", "draw.io", "Créer et modifier des diagrammes draw.io : bibliothèque de formes, guide de syntaxe, pages.", "design", "drawio", "https://mcp.draw.io/mcp", Open, "https://github.com/jgraph/drawio-mcp"),
    e("excalidraw", "Excalidraw", "Dessiner des schémas au trait dessiné à la main (serveur officiel d'Excalidraw).", "design", "excalidraw", "https://mcp.excalidraw.com/mcp", Open, "https://github.com/excalidraw/excalidraw-mcp"),
    e("mermaid", "Mermaid", "Créer et relire des diagrammes Mermaid (serveur officiel de Mermaid Chart).", "design", "mermaid", "https://mcp.mermaid.ai/mcp", Oauth, "https://docs.mermaidchart.com/ai/mcp-server"),
    e("intercom", "Intercom", "Conversations et contacts du support client.", "gestion", "intercom", "https://mcp.intercom.com/mcp", Oauth, "https://developers.intercom.com/docs/guides/mcp"),
    e("stripe", "Stripe", "Clients, paiements, abonnements et factures.", "finance", "stripe", "https://mcp.stripe.com", Oauth, "https://docs.stripe.com/mcp"),
    e("paypal", "PayPal", "Commandes, factures et transactions.", "finance", "paypal", "https://mcp.paypal.com/mcp", Oauth, "https://developer.paypal.com/tools/mcp-server/"),
];

pub(crate) fn find(name: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|x| x.name == name)
}

impl Entry {
    pub(crate) fn required_env(&self) -> Vec<&'static str> {
        match self.auth {
            Auth::Token(v) => vec![v],
            _ => vec![],
        }
    }

    /// L'entrée `mcp_servers.<name>` à écrire.
    pub(crate) fn config_entry(&self) -> Value {
        let mut v = json!({ "url": self.url });
        match self.auth {
            Auth::Oauth => v["auth"] = json!("oauth"),
            Auth::Token(var) => {
                v["headers"] = json!({ "Authorization": format!("Bearer ${{{var}}}") })
            }
            Auth::None => {}
        }
        v
    }

    /// La ligne du catalogue, `installed` selon `config.yaml`.
    pub(crate) fn row(&self, installed: bool) -> Value {
        let auth_type = match self.auth {
            Auth::None => "none",
            Auth::Oauth => "oauth",
            Auth::Token(_) => "token",
        };
        let required_env = self.required_env();
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "category": self.category,
            "icon": self.icon,
            "transport": "http",
            "url": self.url,
            "auth_type": auth_type,
            "required_env": required_env,
            "docs_url": self.docs,
            "installed": installed,
            // Un second mode existe : `npx` épinglé lancé par le démon MCP (liste fermée `neo_core::mcp_builtin`).
            "local": neo_core::mcp_builtin::package_for_server(self.name).is_some(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_is_a_valid_server() {
        let mut seen = std::collections::BTreeSet::new();
        for x in ENTRIES {
            assert!(seen.insert(x.name), "duplicate {}", x.name);
            let entry: neo_store::config::McpServerEntry =
                serde_json::from_value(x.config_entry()).expect(x.name);
            neo_store::config::validate_mcp_server(x.name, &entry, false).expect(x.name);
            assert!(!x.title.is_empty() && !x.description.is_empty());
        }
    }

    #[test]
    fn drawio_offers_both_a_remote_url_and_a_local_install() {
        let x = find("drawio").unwrap();
        assert_eq!(x.name, crate::drawio_mcp::SERVER_NAME);
        assert_eq!(x.row(false)["local"], true);
        assert_eq!(find("mermaid").unwrap().row(false)["local"], false);
    }
}
