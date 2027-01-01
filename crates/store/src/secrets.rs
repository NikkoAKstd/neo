//! Coffre de secrets nommés et résolution d'un secret par nom.
//!
//! # Résolution
//! [`resolve_secret`] : `<home>/.env`, puis l'environnement du processus (comportement historique
//! de [`crate::config::read_secret`], inchangé), PUIS le coffre. Toutes les lectures de secrets du
//! serveur (clés de providers, `${SECRET}` des commandes à identifiants, clé de recherche web, MCP)
//! passent par cette fonction : `read_secret` la réutilise.
//!
//! # Coffre
//! Un fichier chiffré `<data_dir>/vault.enc` (0600, écriture atomique) : AES-256-GCM (`ring`),
//! en-tête `HVLT` + version 1 (authentifié comme AAD), nonce aléatoire de 96 bits NEUF à chaque
//! écriture. Texte clair : un objet JSON `{"v":1,"secrets":{NOM: valeur}}`. NOM = nom de variable
//! d'environnement valide, valeur de 8 Kio au plus, 256 secrets au plus.
//!
//! # Clé
//! Jamais dans le dossier de données ni dans le dossier du coffre. Deux sources, dans cet ordre :
//! 1. `vault.key_file` (config humaine) : chemin absolu d'un fichier régulier (pas un lien), de mode
//!    0600 ou 0400, propriété de l'utilisateur du serveur, contenant 32 octets en base64 ;
//! 2. la variable d'environnement `NEO_VAULT_KEY` : 32 octets en base64.
//!
//! Aucune clé par défaut. Aucune phrase de passe : pas de KDF dans les dépendances hors ligne, donc
//! une clé aléatoire de 32 octets est exigée (`openssl rand -base64 32`). Sans clé valide, le coffre est
//! INDISPONIBLE : lectures vides, écritures refusées avec un message clair. Un coffre qu'on ne sait
//! pas déchiffrer (mauvaise clé, fichier abîmé) n'est jamais réécrit.
//!
//! Rien ici n'écrit une valeur dans une erreur ni dans un journal.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};

use crate::config::{lock_writes, write_atomic_unlocked, Config};

/// Nom du fichier chiffré dans le dossier de données.
pub const VAULT_FILE: &str = "vault.enc";
/// Variable d'environnement qui porte la clé du coffre (seconde source).
pub const VAULT_KEY_ENV: &str = "NEO_VAULT_KEY";
/// Taille maximale d'une valeur de secret.
pub const MAX_SECRET_BYTES: usize = 8 * 1024;
/// Nombre maximal de secrets.
pub const MAX_SECRETS: usize = 4096;
/// Taille maximale du fichier chiffré lu.
const MAX_FILE_BYTES: u64 = (MAX_SECRETS * (MAX_SECRET_BYTES + 256) + 4096) as u64;

const MAGIC: &[u8; 4] = b"HVLT";
const VERSION: u8 = 1;
const HEADER_LEN: usize = 4 + 1;

/// D'où vient la valeur d'un secret résolu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretSource {
    /// The company's folder of secrets (`vault.secrets_folder`): read-only in neo, wins over the rest.
    Company,
    /// `<home>/.env` ou environnement du processus.
    Env,
    Vault,
}

impl SecretSource {
    pub fn as_str(self) -> &'static str {
        match self {
            SecretSource::Company => "company",
            SecretSource::Env => "env",
            SecretSource::Vault => "vault",
        }
    }
}

/// Pourquoi une opération du coffre échoue (jamais une valeur).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VaultError {
    #[error("the secret vault is unavailable: {0}")]
    Unavailable(String),
    #[error("invalid secret name: {0}")]
    InvalidName(String),
    #[error("invalid secret value: {0}")]
    InvalidValue(String),
    #[error("the vault is full (at most {MAX_SECRETS} secrets)")]
    Full,
    #[error("the vault could not be written")]
    Io,
}

/// Nom de variable d'environnement valide : `[A-Za-z_][A-Za-z0-9_]{0,127}`.
pub fn valid_secret_name(name: &str) -> bool {
    let b = name.as_bytes();
    (1..=128).contains(&b.len())
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

/// Noms que le coffre refuse même s'ils sont déclarés : ils pilotent le chargeur dynamique, le
/// shell, le chemin des programmes, les proxys ou la confiance TLS d'un processus.
pub fn reserved_secret_name(name: &str) -> bool {
    let u = name.to_ascii_uppercase();
    const EXACT: &[&str] = &[
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "SHELL",
        "PWD",
        "OLDPWD",
        "IFS",
        "TMPDIR",
        "TMP",
        "TEMP",
        "TERM",
        "LANG",
        "ENV",
        "BASH_ENV",
        "SHELLOPTS",
        "BASHOPTS",
        "PS4",
        "PROMPT_COMMAND",
        "NODE_OPTIONS",
        "PYTHONPATH",
        "PYTHONHOME",
        "PYTHONSTARTUP",
        "PERL5LIB",
        "PERL5OPT",
        "RUBYLIB",
        "RUBYOPT",
        "CLASSPATH",
        "JAVA_TOOL_OPTIONS",
        "EDITOR",
        "VISUAL",
        "PAGER",
        "MAIL",
        "DISPLAY",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "FTP_PROXY",
        "NIX_PATH",
        "MALLOC_CONF",
    ];
    const PREFIXES: &[&str] = &[
        "LD_",
        "DYLD_",
        "LC_",
        "NEO_",
        "HERMES_", // still read as NEO_*, see `legacy`
        "SSH_",
        "GIT_",
        "XDG_",
        "LISTEN_",
        "SYSTEMD_",
        "NOTIFY_",
        "SSL_",
        "CURL_",
        "REQUESTS_",
        "GCONV_",
    ];
    EXACT.contains(&u.as_str()) || PREFIXES.iter().any(|p| u.starts_with(p))
}

fn secret_value_check(value: &str) -> Result<(), VaultError> {
    if value.is_empty() {
        return Err(VaultError::InvalidValue("empty".into()));
    }
    if value.len() > MAX_SECRET_BYTES {
        return Err(VaultError::InvalidValue(format!(
            "longer than {MAX_SECRET_BYTES} bytes"
        )));
    }
    if value.contains('\0') {
        return Err(VaultError::InvalidValue("contains a NUL byte".into()));
    }
    // Control characters and Unicode line breaks (CR, U+0085, U+2028, U+2029) split a value in a
    // `.env`, a header or a command line: only `\n` and `\t` stay (multi-line keys).
    if let Some(c) = value.chars().find(|c| {
        (c.is_control() && !matches!(c, '\n' | '\t')) || matches!(c, '\u{2028}' | '\u{2029}')
    }) {
        return Err(VaultError::InvalidValue(format!(
            "contains a control character (U+{:04X})",
            c as u32
        )));
    }
    Ok(())
}

/// Décode une clé de 32 octets en base64 (alphabet standard ou URL, avec ou sans bourrage).
fn decode_key(text: &str) -> Result<[u8; 32], String> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    let t = text.trim();
    let decoded = STANDARD
        .decode(t)
        .or_else(|_| STANDARD_NO_PAD.decode(t))
        .or_else(|_| URL_SAFE.decode(t))
        .or_else(|_| URL_SAFE_NO_PAD.decode(t))
        .map_err(|_| {
            "the key must be 32 random bytes in base64 (for example `openssl rand -base64 32`)"
                .to_string()
        })?;
    <[u8; 32]>::try_from(decoded.as_slice())
        .map_err(|_| "the key must be exactly 32 bytes (base64)".to_string())
}

#[cfg(unix)]
fn check_key_file(path: &Path) -> Result<[u8; 32], String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    if !path.is_absolute() {
        return Err("vault.key_file must be an absolute path".into());
    }
    let mut f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| {
            let why = match (e.kind(), e.raw_os_error()) {
                (io::ErrorKind::NotFound, _) => "it does not exist",
                (io::ErrorKind::PermissionDenied, _) => {
                    "the user running the server is not allowed to read it"
                }
                (_, Some(libc::ELOOP)) => "it is a symbolic link",
                _ => "it is not readable",
            };
            format!(
                "the vault key file {} cannot be opened: {why}",
                path.display()
            )
        })?;
    let md = f
        .metadata()
        .map_err(|_| "the vault key file cannot be inspected".to_string())?;
    if !md.is_file() {
        return Err("the vault key file is not a regular file".into());
    }
    // SAFETY: geteuid has no precondition and cannot fail.
    let euid = unsafe { libc::geteuid() };
    if md.uid() != euid {
        return Err("the vault key file must belong to the user running the server".into());
    }
    if md.mode() & 0o077 != 0 {
        return Err("the vault key file must be mode 0600 or 0400".into());
    }
    if md.len() > 1024 {
        return Err("the vault key file is too large".into());
    }
    let mut text = String::new();
    f.by_ref()
        .take(1025)
        .read_to_string(&mut text)
        .map_err(|_| "the vault key file is not readable text".to_string())?;
    decode_key(&text)
}

#[cfg(not(unix))]
fn check_key_file(_path: &Path) -> Result<[u8; 32], String> {
    Err("a vault key file needs a unix system; use NEO_VAULT_KEY".into())
}

/// Le chemin est-il dans `dir` (ou `dir` lui-même) ? Chemins canoniques quand ils existent.
fn inside(path: &Path, dir: &Path) -> bool {
    let canon = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let parent = path.parent().map(canon).unwrap_or_default();
    parent.starts_with(canon(dir))
}

/// Le coffre. Se partage (`Arc`) ; chaque lecture relit le fichier (une clé ou un secret changé est
/// pris en compte sans redémarrage).
pub struct Vault {
    path: PathBuf,
    key: Result<[u8; 32], String>,
    write: Mutex<()>,
    /// The file as last read or written, still encrypted: a vault that existed and is gone is an outage (the shared
    /// folder is not there), not an empty vault.
    last: Mutex<Option<Vec<u8>>>,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vault")
            .field("path", &self.path)
            .field("available", &self.key.is_ok())
            .finish()
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        if let Ok(k) = &mut self.key {
            for b in k.iter_mut() {
                // Best effort: the compiler may still keep a copy elsewhere.
                *b = std::hint::black_box(0);
            }
        }
    }
}

type Secrets = BTreeMap<String, String>;

impl Vault {
    /// Ouvre le coffre de `data_dir`. N'échoue jamais : une clé absente ou refusée rend le coffre
    /// indisponible (voir [`Vault::unavailable_reason`]). `key_file` : réglage `vault.key_file` (vide :
    /// aucun) ; `env_key` : valeur de `NEO_VAULT_KEY`. `keep_out` : dossiers où la clé ne doit
    /// pas se trouver (en plus du dossier de données).
    pub fn open(
        data_dir: &Path,
        keep_out: &[&Path],
        key_file: &str,
        env_key: Option<&str>,
    ) -> Vault {
        let key = if !key_file.trim().is_empty() {
            let p = Path::new(key_file.trim());
            if keep_out
                .iter()
                .copied()
                .chain([data_dir])
                .any(|d| inside(p, d))
            {
                Err(
                    "the vault key file must not live in the data directory or the home directory"
                        .to_string(),
                )
            } else {
                check_key_file(p)
            }
        } else if let Some(k) = env_key.filter(|k| !k.trim().is_empty()) {
            decode_key(k)
        } else {
            Err(format!(
                "no key configured (set vault.key_file or the {VAULT_KEY_ENV} environment variable)"
            ))
        };
        Vault {
            path: data_dir.join(VAULT_FILE),
            key,
            write: Mutex::new(()),
            last: Mutex::new(None),
        }
    }

    /// Ouvre d'après la config et l'environnement du processus.
    pub fn from_config(config: &Config, home: &Path) -> Vault {
        // The key of the vault may come from the same folder as the other secrets.
        let env_key = crate::secrets_folder::folder_for(home)
            .and_then(|f| f.get(VAULT_KEY_ENV))
            .or_else(|| std::env::var(VAULT_KEY_ENV).ok());
        Vault::open(
            &config.data_dir,
            &[home],
            &config.vault.key_file,
            env_key.as_deref(),
        )
    }

    pub fn is_available(&self) -> bool {
        self.key.is_ok()
    }

    /// Pourquoi le coffre est indisponible (jamais la clé).
    pub fn unavailable_reason(&self) -> Option<&str> {
        self.key.as_ref().err().map(String::as_str)
    }

    fn cipher(&self) -> Result<LessSafeKey, VaultError> {
        let key = self
            .key
            .as_ref()
            .map_err(|e| VaultError::Unavailable(e.clone()))?;
        let unbound = UnboundKey::new(&AES_256_GCM, key)
            .map_err(|_| VaultError::Unavailable("unusable key".into()))?;
        Ok(LessSafeKey::new(unbound))
    }

    /// Lit et déchiffre le coffre ; fichier absent : vide.
    fn load(&self) -> Result<Secrets, VaultError> {
        self.cipher()?;
        let bytes = match read_vault_file(&self.path) {
            Ok(Some(b)) => b,
            Ok(None) if self.last().is_some() => {
                return Err(VaultError::Unavailable(
                    "the vault file is gone: is the data folder still mounted?".into(),
                ))
            }
            Ok(None) => return Ok(Secrets::new()),
            Err(m) => return Err(VaultError::Unavailable(m)),
        };
        let secrets = self.decrypt(&bytes)?;
        *self.last() = Some(bytes);
        Ok(secrets)
    }

    fn last(&self) -> std::sync::MutexGuard<'_, Option<Vec<u8>>> {
        self.last.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn decrypt(&self, bytes: &[u8]) -> Result<Secrets, VaultError> {
        let cipher = self.cipher()?;
        let corrupt = || {
            VaultError::Unavailable(
                "the vault file cannot be decrypted with the configured key (wrong key or damaged file)"
                    .into(),
            )
        };
        if bytes.len() < HEADER_LEN + NONCE_LEN + AES_256_GCM.tag_len()
            || &bytes[..4] != MAGIC
            || bytes[4] != VERSION
        {
            return Err(corrupt());
        }
        let nonce = Nonce::try_assume_unique_for_key(&bytes[HEADER_LEN..HEADER_LEN + NONCE_LEN])
            .map_err(|_| corrupt())?;
        let mut buf = bytes[HEADER_LEN + NONCE_LEN..].to_vec();
        let plain = cipher
            .open_in_place(nonce, Aad::from(&bytes[..HEADER_LEN]), &mut buf)
            .map_err(|_| corrupt())?;
        let v: serde_json::Value = serde_json::from_slice(plain).map_err(|_| corrupt())?;
        let map = v
            .get("secrets")
            .and_then(|s| s.as_object())
            .ok_or_else(corrupt)?;
        let mut out = Secrets::new();
        for (k, v) in map {
            if let Some(s) = v.as_str() {
                out.insert(k.clone(), s.to_owned());
            }
        }
        Ok(out)
    }

    fn store(&self, secrets: &Secrets) -> Result<(), VaultError> {
        let cipher = self.cipher()?;
        let mut body = serde_json::to_vec(&serde_json::json!({"v": 1, "secrets": secrets}))
            .map_err(|_| VaultError::Io)?;
        let mut nonce_bytes = [0u8; NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce_bytes)
            .map_err(|_| VaultError::Unavailable("no random source".into()))?;
        let mut out = Vec::with_capacity(HEADER_LEN + NONCE_LEN + body.len() + 16);
        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        out.extend_from_slice(&nonce_bytes);
        let tag = cipher
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::from(&out[..HEADER_LEN]),
                &mut body,
            )
            .map_err(|_| VaultError::Io)?;
        out.extend_from_slice(&body);
        out.extend_from_slice(tag.as_ref());
        let _guard = lock_writes();
        if let Some(dir) = self.path.parent() {
            crate::create_private_dir_all(dir).map_err(|_| VaultError::Io)?;
        }
        write_atomic_unlocked(&self.path, &out, Some(0o600), || Ok(()))
            .map_err(|_| VaultError::Io)?;
        *self.last() = Some(out);
        Ok(())
    }

    /// La valeur du secret, `None` si absent ou si le coffre est indisponible.
    pub fn get(&self, name: &str) -> Option<String> {
        self.load().ok()?.remove(name)
    }

    /// The values of `names`, in one read of the vault; a missing one is left out.
    pub fn pick(&self, names: &[String]) -> Vec<(String, String)> {
        if names.is_empty() {
            return Vec::new();
        }
        let mut all = self.load().unwrap_or_default();
        names
            .iter()
            .filter_map(|n| all.remove(n).map(|v| (n.clone(), v)))
            .collect()
    }

    /// Noms enregistrés (jamais les valeurs) ; vide si indisponible.
    pub fn names(&self) -> Vec<String> {
        self.load()
            .map(|m| m.into_keys().collect())
            .unwrap_or_default()
    }

    /// Toutes les valeurs, pour le masquage des sorties (jamais pour une réponse). A vault that cannot be read any
    /// more still masks the values it last had.
    pub fn values(&self) -> Vec<String> {
        self.load()
            .or_else(|e| match self.last().as_deref() {
                Some(bytes) => self.decrypt(bytes),
                None => Err(e),
            })
            .map(|m| m.into_values().collect())
            .unwrap_or_default()
    }

    /// Un secret peut-il être gardé ? À demander avant un travail qui finit par [`Vault::set`].
    pub fn ready(&self) -> Result<(), VaultError> {
        self.cipher()?;
        self.load().map(|_| ())
    }

    /// Enregistre (ou remplace) un secret.
    pub fn set(&self, name: &str, value: &str) -> Result<(), VaultError> {
        if !valid_secret_name(name) {
            return Err(VaultError::InvalidName(
                "1 to 128 characters among A-Z a-z 0-9 _, not starting with a digit".into(),
            ));
        }
        secret_value_check(value)?;
        let _w = self.write.lock().unwrap_or_else(|p| p.into_inner());
        let mut all = self.load()?;
        if !all.contains_key(name) && all.len() >= MAX_SECRETS {
            return Err(VaultError::Full);
        }
        all.insert(name.to_owned(), value.to_owned());
        self.store(&all)
    }

    /// Writes the vault again under another key (`openssl rand -base64 32`). The file is replaced in one step: an
    /// interruption leaves the former one whole, and once replaced the former key opens nothing.
    pub fn rekey(&self, new_key: &str) -> Result<usize, VaultError> {
        let key = decode_key(new_key).map_err(VaultError::InvalidValue)?;
        let _w = self.write.lock().unwrap_or_else(|p| p.into_inner());
        let all = self.load()?;
        let next = Vault {
            path: self.path.clone(),
            key: Ok(key),
            write: Mutex::new(()),
            last: Mutex::new(None),
        };
        next.store(&all)?;
        Ok(all.len())
    }

    /// Retire un secret ; `Ok(false)` s'il n'y était pas.
    pub fn remove(&self, name: &str) -> Result<bool, VaultError> {
        if !valid_secret_name(name) {
            return Err(VaultError::InvalidName("not a valid name".into()));
        }
        let _w = self.write.lock().unwrap_or_else(|p| p.into_inner());
        let mut all = self.load()?;
        if all.remove(name).is_none() {
            return Ok(false);
        }
        self.store(&all)?;
        Ok(true)
    }
}

/// Lit le fichier du coffre : `None` s'il n'existe pas ; refuse un lien, un fichier non régulier,
/// trop gros, ouvert à d'autres utilisateurs (mode ≠ 0600/0400) ou d'un autre propriétaire.
fn read_vault_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let mut f = match fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("the vault file cannot be opened (a symbolic link?)".into()),
        };
        let md = f
            .metadata()
            .map_err(|_| "the vault file cannot be inspected".to_string())?;
        // SAFETY: geteuid has no precondition and cannot fail.
        let euid = unsafe { libc::geteuid() };
        if !md.is_file() || md.uid() != euid || md.mode() & 0o077 != 0 || md.len() > MAX_FILE_BYTES
        {
            return Err("the vault file is not a private regular file of the server user".into());
        }
        let mut buf = Vec::with_capacity(md.len() as usize);
        f.read_to_end(&mut buf)
            .map_err(|_| "the vault file cannot be read".to_string())?;
        Ok(Some(buf))
    }
    #[cfg(not(unix))]
    {
        match fs::read(path) {
            Ok(b) if (b.len() as u64) <= MAX_FILE_BYTES => Ok(Some(b)),
            Ok(_) => Err("the vault file is too large".into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err("the vault file cannot be read".into()),
        }
    }
}

// ----------------------------------------------------------------- registre et résolution

static VAULTS: RwLock<BTreeMap<PathBuf, Arc<Vault>>> = RwLock::new(BTreeMap::new());

/// Associe un coffre à un `home` : dès lors, [`resolve_secret`] et `read_secret` de ce `home`
/// consultent le coffre après `.env` et l'environnement. Remplace l'association précédente.
pub fn register_vault(home: &Path, vault: Arc<Vault>) {
    VAULTS
        .write()
        .unwrap_or_else(|p| p.into_inner())
        .insert(home.to_path_buf(), vault);
}

/// Le coffre associé à ce `home`, s'il y en a un.
pub fn vault_for(home: &Path) -> Option<Arc<Vault>> {
    VAULTS
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .get(home)
        .cloned()
}

/// Secrets lent to a throwaway `home`, in memory only (see [`lend_secrets`]).
static LENT: RwLock<BTreeMap<PathBuf, BTreeMap<String, String>>> = RwLock::new(BTreeMap::new());

/// Gives `home` the values of `names` as `from` resolves them, for as long as the returned guard lives:
/// a benchmark runs in a data folder of its own, which needs the keys of the model providers and nothing
/// else. Nothing is written to disk.
pub fn lend_secrets(from: &Path, home: &Path, names: &[String]) -> Lent {
    let values = names
        .iter()
        .filter_map(|n| resolve_secret(from, n).map(|v| (n.clone(), v)))
        .collect();
    LENT.write()
        .unwrap_or_else(|p| p.into_inner())
        .insert(home.to_path_buf(), values);
    Lent(home.to_path_buf())
}

/// Takes the lent secrets back when dropped.
pub struct Lent(PathBuf);

impl Drop for Lent {
    fn drop(&mut self) {
        LENT.write()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.0);
    }
}

/// Un secret par nom et sa provenance : `.env`, environnement du processus, puis coffre. Une valeur
/// d'environnement vide cède la place au coffre (elle reste le résultat s'il n'a rien).
pub fn resolve_secret_source(home: &Path, name: &str) -> Option<(String, SecretSource)> {
    let lent = LENT.read().unwrap_or_else(|p| p.into_inner());
    if let Some(v) = lent.get(home).and_then(|l| l.get(name)) {
        return Some((v.clone(), SecretSource::Env));
    }
    drop(lent);
    if let Some(v) = crate::secrets_folder::folder_for(home).and_then(|f| f.get(name)) {
        return Some((v, SecretSource::Company));
    }
    let env = crate::config::read_env_secret(home, name);
    if let Some(v) = env.as_ref().filter(|v| !v.trim().is_empty()) {
        return Some((v.clone(), SecretSource::Env));
    }
    if let Some(v) = vault_for(home).and_then(|v| v.get(name)) {
        return Some((v, SecretSource::Vault));
    }
    env.map(|v| (v, SecretSource::Env))
}

/// Un secret par nom (voir [`resolve_secret_source`]).
pub fn resolve_secret(home: &Path, name: &str) -> Option<String> {
    resolve_secret_source(home, name).map(|(v, _)| v)
}

/// La porte d'entrée générique pour les autres modules (MCP, OAuth…) : une résolution liée à un `home`.
#[derive(Debug, Clone)]
pub struct SecretStore {
    home: PathBuf,
}

impl SecretStore {
    pub fn new(home: &Path) -> SecretStore {
        SecretStore {
            home: home.to_path_buf(),
        }
    }

    pub fn resolve(&self, name: &str) -> Option<String> {
        resolve_secret(&self.home, name)
    }

    pub fn source(&self, name: &str) -> Option<SecretSource> {
        resolve_secret_source(&self.home, name).map(|(_, s)| s)
    }
}

// ----------------------------------------------------------------- variables déclarées

/// Une variable de secret que `config.yaml` référence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredSecret {
    /// `provider`, `search` ou `tool`.
    pub category: &'static str,
    pub description: String,
    /// Le provider concerné, pour la catégorie `provider`.
    pub provider: Option<String>,
    /// Un changement de la valeur n'est pris en compte qu'après un redémarrage du serveur (la
    /// clé de recherche web et les serveurs MCP la figent au démarrage). Les clés de providers et
    /// les `${SECRET}` des commandes à identifiants sont relus à chaque appel.
    pub restart_required: bool,
    /// Only read when another variable is not set (`GH_TOKEN` after `GITHUB_TOKEN`): a screen
    /// lists it only once it has a value.
    pub fallback: bool,
}

const CODE_GITHUB_TOKEN: &str = "GitHub token of the code mode";

fn refs_of(template: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(i) = rest.find("${") {
        let after = &rest[i + 2..];
        let Some(end) = after.find('}') else { break };
        let name = &after[..end];
        if !rest[..i].ends_with('$') && valid_secret_name(name) {
            out.push(name.to_owned());
        }
        rest = &after[end + 1..];
    }
    out
}

/// Les seules variables que le coffre accepte : celles que la config humaine référence
/// (`*.api_key_env`, `${SECRET}` des commandes à identifiants et des serveurs MCP).
pub fn declared_secrets(config: &Config) -> BTreeMap<String, DeclaredSecret> {
    let mut out: BTreeMap<String, DeclaredSecret> = BTreeMap::new();
    let mut add = |name: &str,
                   category: &'static str,
                   description: String,
                   provider: Option<String>,
                   restart_required: bool| {
        out.entry(name.to_owned())
            .and_modify(|d| d.restart_required |= restart_required)
            .or_insert(DeclaredSecret {
                category,
                description,
                provider,
                restart_required,
                fallback: false,
            });
    };
    for (name, p) in config.effective_providers() {
        let var = p.api_key_env.trim();
        if !var.is_empty() && valid_secret_name(var) {
            add(
                var,
                "provider",
                format!("API key of the {name} provider"),
                Some(name.clone()),
                false,
            );
        }
        if let Some(o) = &p.oauth {
            let var = o.client_secret_env.trim();
            if !var.is_empty() && valid_secret_name(var) {
                add(
                    var,
                    "provider",
                    format!("OAuth client secret of the {name} provider"),
                    Some(name.clone()),
                    false,
                );
            }
        }
    }
    let var = config.web.search.api_key_env.trim();
    if valid_secret_name(var) {
        add(
            var,
            "search",
            "API key of the web search provider".into(),
            None,
            true,
        );
    }
    // The other search providers (one variable each) and the xAI key of `x_search`: read when the
    // tools are built, so a change needs a restart.
    for prov in config.web.search.chain() {
        if matches!(prov, "searxng" | "duckduckgo") {
            continue;
        }
        let var = config.web.search.key_env_for(prov).trim();
        if valid_secret_name(var) {
            add(
                var,
                "search",
                format!("API key of the {prov} search provider"),
                None,
                true,
            );
        }
    }
    let var = config.web.x_search.api_key_env.trim();
    if valid_secret_name(var) {
        add(var, "search", "xAI key of x_search".into(), None, true);
    }
    // Read at each use: no restart.
    let var = config.memory.http.api_key_env.trim();
    if valid_secret_name(var) {
        add(
            var,
            "tool",
            "API key of the HTTP memory service".into(),
            None,
            false,
        );
    }
    let var = config.model_ranking.api_key_env.trim();
    if valid_secret_name(var) {
        add(
            var,
            "tool",
            "API key of Artificial Analysis".into(),
            None,
            false,
        );
    }
    // With no name of its own, the code mode looks at GH_TOKEN after GITHUB_TOKEN: added last,
    // so that it is a fallback only when nothing else names it.
    let gh_fallback = config.code.enabled && config.code.token_env.is_empty();
    for var in config.code.token_names() {
        if gh_fallback && var == "GH_TOKEN" {
            continue;
        }
        add(var, "tool", CODE_GITHUB_TOKEN.into(), None, false);
    }
    for var in config.code.gitlab_token_names() {
        add(
            var,
            "tool",
            "GitLab token of the code mode".into(),
            None,
            false,
        );
    }
    let chat = &config.chat;
    for (on, var, what) in [
        (
            chat.slack.enabled,
            &chat.slack.app_token_env,
            "app-level token of Slack (xapp-…)",
        ),
        (
            chat.slack.enabled,
            &chat.slack.bot_token_env,
            "bot token of Slack (xoxb-…)",
        ),
        (
            chat.teams.enabled,
            &chat.teams.secret_env,
            "client secret of the Teams bot",
        ),
    ] {
        if on {
            add(var, "tool", what.into(), None, true);
        }
    }
    for t in &config.webhooks.targets {
        let var = t.secret_env.trim();
        if valid_secret_name(var) {
            add(
                var,
                "tool",
                format!("signing secret of the webhook {}", t.id),
                None,
                false,
            );
        }
    }
    for (cmd, e) in &config.tools.credentials {
        for t in e.env.values() {
            for n in refs_of(t) {
                add(
                    &n,
                    "tool",
                    format!("secret used by the credentialed command {cmd}"),
                    None,
                    false,
                );
            }
        }
    }
    for (srv, e) in &config.mcp_servers {
        // Read again when the MCP servers are reloaded, which storing one of these triggers: no restart.
        if let Some(var) = e
            .oauth
            .as_ref()
            .and_then(|o| o.client_secret_env.as_deref())
        {
            if valid_secret_name(var) {
                add(
                    var,
                    "tool",
                    format!("OAuth client secret of the MCP server {srv}"),
                    None,
                    false,
                );
            }
        }
        for t in e.env.values().chain(e.headers.values()) {
            for n in refs_of(t) {
                add(
                    &n,
                    "tool",
                    format!("secret used by the MCP server {srv}"),
                    None,
                    false,
                );
            }
        }
    }
    if gh_fallback {
        out.entry("GH_TOKEN".into()).or_insert(DeclaredSecret {
            category: "tool",
            description: CODE_GITHUB_TOKEN.into(),
            provider: None,
            restart_required: false,
            fallback: true,
        });
    }
    out.retain(|n, _| !reserved_secret_name(n));
    out
}

/// Les valeurs des secrets que le serveur connaît (variables déclarées résolues, tout le coffre,
/// clé du coffre), pour les masquer où qu'elles apparaissent. Jamais envoyé ailleurs.
pub fn known_secret_values(config: &Config, home: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in declared_secrets(config).keys() {
        if let Some(v) = resolve_secret(home, name) {
            out.push(v);
        }
    }
    if let Some(v) = vault_for(home) {
        out.extend(v.values());
    }
    // Whatever the folder of the company gives is hidden too, declared or not.
    if let Some(f) = crate::secrets_folder::folder_for(home) {
        out.extend(f.names().iter().filter_map(|n| f.get(n)));
    }
    if let Ok(k) = std::env::var(VAULT_KEY_ENV) {
        out.push(k.trim().to_owned());
    }
    out.retain(|v| !v.is_empty());
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod lent_tests {
    use super::*;

    #[test]
    fn lent_secrets_last_as_long_as_the_guard() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        fs::write(from.path().join(".env"), "LENT_A=one\nLENT_B=two\n").unwrap();
        let guard = lend_secrets(from.path(), to.path(), &["LENT_A".to_owned()]);
        assert_eq!(resolve_secret(to.path(), "LENT_A").as_deref(), Some("one"));
        assert_eq!(resolve_secret(to.path(), "LENT_B"), None);
        assert!(!to.path().join(".env").exists());
        drop(guard);
        assert_eq!(resolve_secret(to.path(), "LENT_A"), None);
    }
}
