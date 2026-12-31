//! Rôles (`auth.readers`, `auth.operators`) : ce qu'un login connecté peut faire.
//!
//! * lecteur : voir (sessions, tableaux, mémoire, réglages), rien d'autre : aucun tour, aucune écriture ;
//! * opérateur : converser et lancer des tâches, sans toucher à la configuration, aux secrets, aux providers, aux
//!   serveurs MCP, aux plugins, aux profils ni redémarrer le serveur ;
//! * administrateur : tout (le rôle de tout login admis qui n'est dans aucune liste).
//!
//! Une liste blanche pour le lecteur (une méthode ou un chemin inconnu lui est refusé), une liste noire pour
//! l'opérateur. Le contrôle REST est un middleware ; le contrôle WebSocket est dans le dispatcheur.

use neo_store::config::Role;

/// Toujours permis, quel que soit le rôle : se connecter et ouvrir un socket.
const OPEN: &[&str] = &[
    "/api/auth/",
    "/auth/",
    "/api/webapp/socket-ticket",
    "/api/mcp/oauth/callback",
];

/// Refusés à l'opérateur et au lecteur, quelle que soit la méthode (secrets, config, providers, redémarrage).
const ADMIN_ALL: &[&str] = &[
    "/api/env",
    "/api/server-config",
    "/api/chat/setup",
    "/api/provider",
    "/api/backup",
    "/api/doctor",
    "/api/semantic",
    "/api/update",
    "/api/automations",
    "/api/engine",
    "/api/import",
    "/api/server",
    // Gouvernance : journal d'audit, annuaire des logins, copies de la base.
    "/api/audit",
    "/api/db-backup",
    // Clés d'appairage des notifications push : en lire une permet d'en envoyer de fausses.
    "/api/plugins/hermex-push/pairing",
];

/// Refusés à l'opérateur et au lecteur pour toute méthode d'écriture.
const ADMIN_WRITE: &[&str] = &[
    // L'annuaire (désactiver, transférer, effacer) ; la lecture est vérifiée par la route (chacun peut
    // exporter ses propres données).
    "/api/users",
    "/api/model/",
    "/api/mcp/",
    "/api/dashboard/",
    "/api/skills/hub",
    "/api/skills/delete",
    // Accepting, revoking or evaluating a version of an agent skill; reading stays open.
    "/api/skills/lifecycle",
    "/api/commands",
    "/api/profiles",
    "/api/tools/toolsets",
    // Écrit dans le même document de réglages que `/api/model/` (créneaux `auxiliary`).
    "/api/config",
    // Le profil sous lequel Oracle travaille et ce qu'il peut faire sans demander.
    "/api/oracle/settings",
    // Installer un éditeur du Studio (télécharge et met en service du code servi aux navigateurs) ; la
    // lecture de l'état reste ouverte à tous.
    "/api/studio",
    // Ouvrir l'adresse d'une tâche à un appelant extérieur, et en lire le secret.
    "/api/cron/hooks",
];

fn under(path: &str, prefix: &str) -> bool {
    let p = prefix.trim_end_matches('/');
    path == p || (path.starts_with(p) && path[p.len()..].starts_with('/'))
}

/// Une requête REST est-elle permise à `role` ?
pub fn rest_allowed(role: Role, method: &str, path: &str) -> bool {
    if role == Role::Admin || OPEN.iter().any(|p| under(path, p)) {
        return true;
    }
    let read = matches!(method, "GET" | "HEAD" | "OPTIONS");
    if role == Role::Reader && !read {
        return false;
    }
    if ADMIN_ALL.iter().any(|p| under(path, p)) {
        return false;
    }
    read || !ADMIN_WRITE.iter().any(|p| under(path, p))
}

/// Méthodes JSON-RPC qui ne font que lire.
pub(crate) const WS_READ: &[&str] = &[
    "session.list",
    "session.most_recent",
    "session.active_list",
    "session.resume",
    "session.events.since",
    "session.control.read",
    "insights.get",
    "model.options",
    "commands.catalog",
    "complete.path",
    "complete.slash",
    "projects.tree",
    "groups.list",
    "groups.state",
    "groups.log",
    "groups.capabilities",
    "mcp.servers.list",
    "mcp.catalog",
    "subagent.list",
    "subagent.roster",
    "subagent.tail",
    "subagent.result",
    "subagent.tasks",
    "fan_out.list",
    "run.list",
    "trace.list",
    "trace.get",
    "trace.timeline",
    "compare.get",
    "code.sessions",
    "code.state",
    "code.diff",
    "code.review",
    "computer.frame",
    "rollback.list",
    "rollback.diff",
    "profiles.list",
    "profiles.get_asset",
    "profiles.describe",
    "workspaces.shared.list",
];

/// Méthodes JSON-RPC qui changent la configuration du serveur : refusées à l'opérateur.
const WS_ADMIN: &[&str] = &[
    "config.set",
    // Le choix du modèle, comme `config.set model`.
    "compare.start",
    "compare.keep",
    "profiles.configure",
    "profiles.create",
    "profiles.set_asset",
    "reload.mcp",
    // Les dossiers de la personne prêtés aux agents.
    "share.list",
    "share.set",
    "skills.reload",
    "mcp.servers.test",
    // Sessions qui partent sans personne, avec l'accès GitHub de celui qui les règle.
    "code.issues",
    "code.issues.save",
    "code.issues.delete",
    "code.issues.hook",
];

/// Une méthode JSON-RPC est-elle permise à `role` ?
pub fn ws_allowed(role: Role, method: &str) -> bool {
    match role {
        Role::Admin => true,
        Role::Operator => !WS_ADMIN.contains(&method),
        Role::Reader => WS_READ.contains(&method),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_reads_only() {
        assert!(rest_allowed(Role::Reader, "GET", "/api/sessions"));
        assert!(!rest_allowed(Role::Reader, "POST", "/api/sessions/import"));
        assert!(!rest_allowed(Role::Reader, "GET", "/api/env"));
        assert!(rest_allowed(Role::Reader, "POST", "/api/auth/ws-ticket"));
        assert!(ws_allowed(Role::Reader, "session.list"));
        assert!(!ws_allowed(Role::Reader, "prompt.submit"));
        assert!(!ws_allowed(Role::Reader, "unknown.method"));
    }

    #[test]
    fn operator_works_but_does_not_administer() {
        assert!(rest_allowed(Role::Operator, "POST", "/api/cron/jobs"));
        assert!(rest_allowed(Role::Operator, "GET", "/api/mcp/servers"));
        assert!(!rest_allowed(Role::Operator, "POST", "/api/mcp/servers"));
        assert!(!rest_allowed(Role::Operator, "PUT", "/api/env"));
        assert!(!rest_allowed(Role::Operator, "GET", "/api/env"));
        assert!(!rest_allowed(Role::Operator, "POST", "/api/server/restart"));
        assert!(!rest_allowed(Role::Operator, "POST", "/api/provider/save"));
        assert!(!rest_allowed(Role::Operator, "POST", "/api/model/declare"));
        assert!(!rest_allowed(Role::Operator, "DELETE", "/api/profiles/x"));
        assert!(!rest_allowed(Role::Operator, "PUT", "/api/commands/x"));
        assert!(rest_allowed(Role::Operator, "GET", "/api/commands"));
        assert!(ws_allowed(Role::Operator, "prompt.submit"));
        assert!(!ws_allowed(Role::Operator, "config.set"));
        assert!(!ws_allowed(Role::Operator, "code.issues.save"));
        assert!(rest_allowed(Role::Admin, "POST", "/api/env"));
    }

    #[test]
    fn studio_state_is_readable_but_installing_is_admin_only() {
        for role in [Role::Reader, Role::Operator, Role::Admin] {
            assert!(rest_allowed(role, "GET", "/api/studio"), "{role:?}");
        }
        for role in [Role::Reader, Role::Operator] {
            assert!(!rest_allowed(role, "POST", "/api/studio/drawio/install"));
        }
        assert!(rest_allowed(
            Role::Admin,
            "POST",
            "/api/studio/drawio/install"
        ));
    }

    #[test]
    fn push_pairing_keys_and_config_writes_are_admin_only() {
        for role in [Role::Reader, Role::Operator] {
            assert!(!rest_allowed(
                role,
                "GET",
                "/api/plugins/hermex-push/pairing"
            ));
        }
        assert!(rest_allowed(Role::Operator, "GET", "/api/config"));
        assert!(!rest_allowed(Role::Operator, "PUT", "/api/config"));
        assert!(!rest_allowed(Role::Reader, "PUT", "/api/config"));
        assert!(rest_allowed(Role::Admin, "PUT", "/api/config"));
        assert!(rest_allowed(
            Role::Admin,
            "GET",
            "/api/plugins/hermex-push/pairing"
        ));
    }
}
