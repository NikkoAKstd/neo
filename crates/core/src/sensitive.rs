//! Liste de refus des fichiers sensibles, appliquée par le démon d'outils AVANT tout
//! accès à une racine de l'hôte, même en `rw`.
//!
//! Reprise adaptée de hermes-agent (`hermes_cli/web_routers/files.py` : `_is_sensitive_filename`,
//! `_is_sensitive_path`, `_SENSITIVE_MANAGED_*` ; `agent/file_safety.py` : `HOME_CREDENTIAL_DIRS`,
//! `HOME_CREDENTIAL_FILES`). Les noms propres au dossier d'état d'hermes-agent (`auth.json`,
//! `mcp-tokens`, caches de secrets...) ne sont pas repris : l'état de ce serveur ne peut pas être
//! une racine (voir [`crate::roots::is_forbidden_root_path`]) et ses fichiers sont des `*.db`.
//!
//! La comparaison est insensible à la casse (`.ENV`, `Id_RSA`), porte sur des composants entiers
//! (`projects/gh` n'est pas `.config/gh`) et sur le chemin NORMALISÉ (le `..` est déjà replié par
//! l'appelant). Ce n'est PAS une frontière pour `shell_exec` ni `execute_code` : un programme lancé
//! par le shell ouvre ce qu'il veut (comme chez upstream : « the terminal tool can still bypass »).

/// Pourquoi un chemin est refusé (texte fixe, sans nom ni chemin).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    CredentialDir,
    CredentialFile,
    EnvFile,
    PrivateKey,
    Database,
    GitConfig,
    BrowserStore,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::CredentialDir => "credential directory",
            Reason::CredentialFile => "credential file",
            Reason::EnvFile => "environment file",
            Reason::PrivateKey => "key or token file",
            Reason::Database => "database or state file",
            Reason::GitConfig => "git configuration",
            Reason::BrowserStore => "browser credential store",
        }
    }
}

/// Dossiers dont tout le sous-arbre est refusé (suite de composants consécutifs, en minuscules).
const DIR_SEQUENCES: &[(&[&str], Reason)] = &[
    (&[".ssh"], Reason::CredentialDir),
    (&[".aws"], Reason::CredentialDir),
    (&[".gnupg"], Reason::CredentialDir),
    (&[".kube"], Reason::CredentialDir),
    (&[".docker"], Reason::CredentialDir),
    (&[".azure"], Reason::CredentialDir),
    (&[".config", "gh"], Reason::CredentialDir),
    (&[".config", "gcloud"], Reason::CredentialDir),
    (&[".config", "rclone"], Reason::CredentialDir),
    (&[".password-store"], Reason::CredentialDir),
    (&[".local", "share", "keyrings"], Reason::CredentialDir),
    (&[".terraform.d"], Reason::CredentialDir),
    (&[".mozilla"], Reason::BrowserStore),
    (&[".thunderbird"], Reason::BrowserStore),
    (&[".config", "google-chrome"], Reason::BrowserStore),
    (&[".config", "chromium"], Reason::BrowserStore),
    (&[".config", "bravesoftware"], Reason::BrowserStore),
    (&[".config", "microsoft-edge"], Reason::BrowserStore),
];

/// Noms de fichiers exacts (minuscules) : identifiants d'outils en ligne de commande.
const FILE_NAMES: &[&str] = &[
    "vault.enc",
    "vault.key",
    ".netrc",
    "_netrc",
    ".pgpass",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    ".htpasswd",
    ".vault-token",
    ".s3cfg",
    ".boto",
    ".dockercfg",
    "authorized_keys",
    "credentials.tfrc.json",
    "secring.gpg",
];

/// Noms exacts des magasins d'identifiants des navigateurs.
const BROWSER_FILES: &[&str] = &[
    "login data",
    "login data for account",
    "logins.json",
    "key3.db",
    "key4.db",
    "cookies",
    "cookies.sqlite",
    "web data",
];

/// Extensions (minuscules, sans le point) : clés, jetons, magasins de clés, bases et états.
const KEY_EXTENSIONS: &[&str] = &[
    "pem", "key", "p12", "pfx", "jks", "keystore", "ppk", "kdbx", "p8", "gpg",
];
const DB_EXTENSIONS: &[&str] = &[
    "db",
    "sqlite",
    "sqlite3",
    "db3",
    "db-wal",
    "db-shm",
    "sqlite-wal",
    "sqlite-shm",
    "db-journal",
];

/// Types de clé après `id_` (`id_rsa`, `id_ed25519_sk`...), avec ou sans `.pub`.
fn is_ssh_identity(lower: &str) -> bool {
    let Some(rest) = lower.strip_prefix("id_") else {
        return false;
    };
    let rest = rest.strip_suffix(".pub").unwrap_or(rest);
    !rest.is_empty()
        && !rest.contains('.')
        && rest
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Le nom d'un fichier (dernier composant) est-il sensible à lui seul ?
pub fn name_reason(name: &str) -> Option<Reason> {
    let lower = name.to_lowercase();
    let lower = lower.as_str();
    if lower.starts_with(".env") {
        return Some(Reason::EnvFile);
    }
    if is_ssh_identity(lower) {
        return Some(Reason::PrivateKey);
    }
    if FILE_NAMES.contains(&lower) {
        return Some(Reason::CredentialFile);
    }
    if BROWSER_FILES.contains(&lower) {
        return Some(Reason::BrowserStore);
    }
    if let Some((_, ext)) = lower.rsplit_once('.') {
        if KEY_EXTENSIONS.contains(&ext) {
            return Some(Reason::PrivateKey);
        }
        if DB_EXTENSIONS.contains(&ext) {
            return Some(Reason::Database);
        }
    }
    // Journaux SQLite sans point de plus (`state.db-journal` est couvert plus haut).
    if lower.ends_with("-wal") || lower.ends_with("-shm") {
        return Some(Reason::Database);
    }
    None
}

/// Un chemin (composants déjà normalisés, sans `.` ni `..`) est-il sensible ? Un composant
/// quelconque qui est un dossier d'identifiants, la suite `.git/config`, ou un nom sensible.
pub fn reason_of_components(comps: &[&str]) -> Option<Reason> {
    let lower: Vec<String> = comps.iter().map(|c| c.to_lowercase()).collect();
    for (seq, reason) in DIR_SEQUENCES {
        if lower.len() >= seq.len()
            && lower
                .windows(seq.len())
                .any(|w| w.iter().zip(seq.iter()).all(|(a, b)| a == b))
        {
            return Some(*reason);
        }
    }
    if lower.windows(2).any(|w| w[0] == ".git" && w[1] == "config") {
        return Some(Reason::GitConfig);
    }
    comps.iter().find_map(|c| name_reason(c))
}

/// Comme [`reason_of_components`] sur un chemin relatif `a/b/c` (les segments vides et `.` sont
/// ignorés ; un `..` est traité comme un nom ordinaire : l'appelant l'a replié avant).
pub fn reason_of_path(rel: &str) -> Option<Reason> {
    let comps: Vec<&str> = rel
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    reason_of_components(&comps)
}

pub fn is_sensitive_path(rel: &str) -> bool {
    reason_of_path(rel).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_trees_and_names() {
        for p in [
            ".ssh/id_custom",
            ".SSH/config",
            "a/.aws/config",
            ".gnupg/private-keys-v1.d/k.key",
            ".kube/config",
            ".docker/config.json",
            ".azure/msal_token_cache.json",
            ".config/gh/hosts.yml",
            ".Config/GH/hosts.yml",
            ".config/gcloud/credentials.db",
            ".netrc",
            ".NPMRC",
            ".pgpass",
            ".env",
            ".ENV",
            ".env.local",
            ".env.prod",
            ".envrc",
            "app/id_rsa",
            "id_ed25519.pub",
            "tls/server.pem",
            "tls/server.KEY",
            "vault.enc",
            "state.db",
            "x/neo.db",
            "data.sqlite3",
            "state.db-wal",
            ".git/config",
            "a/b/.git/config",
            ".mozilla/firefox/p/logins.json",
            "Login Data",
        ] {
            assert!(is_sensitive_path(p), "{p}");
        }
    }

    #[test]
    fn ordinary_paths_stay_readable() {
        for p in [
            "notes.txt",
            "src/main.rs",
            "projects/gh/readme.md",
            ".config/other/x",
            ".git/HEAD",
            ".git/objects/ab/cdef",
            ".gitignore",
            "id_map.json",
            "id_card.txt",
            "identity.md",
            "environment.md",
            "keys.md",
            "monkey.rs",
            "db/schema.sql",
            "README.md",
            "app/.config/gh2/x",
        ] {
            assert!(!is_sensitive_path(p), "{p}");
        }
    }

    #[test]
    fn reasons_have_fixed_texts() {
        assert_eq!(
            reason_of_path(".env").map(Reason::as_str),
            Some("environment file")
        );
        assert_eq!(
            reason_of_path(".ssh/x").map(Reason::as_str),
            Some("credential directory")
        );
        assert_eq!(
            reason_of_path("a.pem").map(Reason::as_str),
            Some("key or token file")
        );
    }
}
