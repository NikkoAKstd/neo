//! Provisionnement automatique d'un démon d'outils par profil (docs/fr/contributing/notes/workspaces.md).
//!
//! Un petit service ROOT (`neo-provisioner`, lancé par systemd à chaque connexion sur une socket que SEUL
//! l'utilisateur du serveur peut ouvrir) crée l'utilisateur Linux et la socket d'un profil à la demande du
//! serveur. C'est le seul composant privilégié : tout ce qui suit sert à ce qu'un serveur compromis ne puisse
//! RIEN d'autre que ce qu'un administrateur ferait déjà pour un nom de profil valide.
//!
//! Ce que le demandeur ne choisit JAMAIS : le shell, le dossier personnel, l'uid, les groupes, la commande, les
//! options, le chemin. Il ne donne qu'un nom, validé ici d'abord (`[a-z0-9][a-z0-9_-]{0,19}`, pas `default`)
//! puis encore par le script de provisionnement. Garde-fous :
//! - authentification du pair par `SO_PEERCRED` (uid du serveur), en plus des droits de la socket ;
//! - une demande par connexion, 256 octets au plus, un délai de lecture ;
//! - nombre de profils provisionnés plafonné, et débit plafonné (fenêtre d'une minute) ;
//! - un utilisateur `neo-p-<nom>` qui existe sans être le nôtre (autre uid, autre dossier, un shell réel) n'est
//!   JAMAIS touché (`name_taken`) ;
//! - AUCUNE suppression de données : l'opération inverse arrête et désactive la socket, rien de plus (le retrait
//!   d'un utilisateur et de ses fichiers reste un acte d'administration : `neo-provision-profile --remove`) ;
//! - le script est lancé par chemin absolu, sans shell, environnement vidé, sortie jetée, délai borné.
//!
//! Les parties pures (validation, lecture de `/etc/passwd`, débit) sont testées sans privilège.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

pub const USER_PREFIX: &str = "neo-p-";
/// 20 : `neo-p-` + nom tient dans les 32 caractères d'un nom d'utilisateur Linux.
pub const MAX_NAME: usize = 20;
/// Taille maximale de la demande (une ligne).
pub const MAX_REQUEST_BYTES: usize = 256;
pub const DEFAULT_MAX_PROFILES: usize = 32;
pub const DEFAULT_MAX_PER_MINUTE: usize = 10;
const RATE_WINDOW_S: u64 = 60;
/// Plage des uids système créés par `useradd --system` (Debian/Ubuntu : 100 à 999).
const SYSTEM_UIDS: std::ops::RangeInclusive<u32> = 100..=999;
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Provision,
    /// Arrête et désactive la socket du profil. Ne supprime ni utilisateur ni fichier.
    Disable,
}

impl Op {
    pub fn as_str(self) -> &'static str {
        match self {
            Op::Provision => "provision",
            Op::Disable => "disable",
        }
    }
}

/// `[a-z0-9][a-z0-9_-]{0,19}`, et pas `default` (qui garde le démon unique).
pub fn valid_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= MAX_NAME
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
        && name != "default"
}

/// La demande : un objet JSON qui a EXACTEMENT les clés `op` et `profile`. Tout le reste est refusé.
pub fn parse_request(line: &[u8]) -> Result<(Op, String), &'static str> {
    if line.len() > MAX_REQUEST_BYTES {
        return Err("bad_request");
    }
    let v: Value = serde_json::from_slice(line).map_err(|_| "bad_request")?;
    let o = v.as_object().ok_or("bad_request")?;
    if o.len() != 2 {
        return Err("bad_request");
    }
    let op = match o.get("op").and_then(Value::as_str) {
        Some("provision") => Op::Provision,
        Some("disable") => Op::Disable,
        _ => return Err("bad_request"),
    };
    let name = o
        .get("profile")
        .and_then(Value::as_str)
        .ok_or("bad_request")?;
    if !valid_name(name) {
        return Err("invalid_name");
    }
    Ok((op, name.to_owned()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserState {
    Absent,
    /// Créé par nous : uid système, dossier `<profiles>/<nom>`, shell sans connexion.
    Ours,
    /// Existe mais n'est pas le nôtre : jamais touché.
    Foreign,
}

/// Lit le texte de `/etc/passwd` (sans NSS : ce que root a sur disque) pour `neo-p-<name>`.
pub fn user_state(passwd: &str, name: &str, profiles_dir: &Path) -> UserState {
    let want = format!("{USER_PREFIX}{name}");
    let home = profiles_dir.join(name);
    for line in passwd.lines() {
        let f: Vec<&str> = line.split(':').collect();
        if f.len() < 7 || f[0] != want {
            continue;
        }
        let uid_ok = f[2].parse::<u32>().is_ok_and(|u| SYSTEM_UIDS.contains(&u));
        let home_ok = Path::new(f[5]) == home;
        let shell_ok = f[6].ends_with("/nologin") || f[6].ends_with("/false");
        return if uid_ok && home_ok && shell_ok {
            UserState::Ours
        } else {
            UserState::Foreign
        };
    }
    UserState::Absent
}

/// L'uid de l'utilisateur `name` d'après `/etc/passwd`.
pub fn uid_of(passwd: &str, name: &str) -> Option<u32> {
    passwd.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() >= 3 && f[0] == name)
            .then(|| f[2].parse().ok())
            .flatten()
    })
}

/// Le débit permet-il une demande de plus ? `history` : instants (secondes) des demandes récentes.
pub fn rate_allows(history: &[u64], now: u64, max: usize) -> bool {
    history
        .iter()
        .filter(|t| now.saturating_sub(**t) < RATE_WINDOW_S)
        .count()
        < max
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_profiles: usize,
    pub max_per_minute: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_profiles: DEFAULT_MAX_PROFILES,
            max_per_minute: DEFAULT_MAX_PER_MINUTE,
        }
    }
}

/// Lance le script de provisionnement. Séparé pour être remplacé dans les tests.
pub trait Runner {
    fn run(&self, op: Op, name: &str) -> Result<(), String>;
}

/// Le vrai : `<script> <nom>` ou `<script> --disable <nom>`, chemin absolu, sans shell, environnement vidé.
pub struct ScriptRunner {
    pub script: PathBuf,
}

impl Runner for ScriptRunner {
    fn run(&self, op: Op, name: &str) -> Result<(), String> {
        use std::process::{Command, Stdio};
        let mut c = Command::new(&self.script);
        if op == Op::Disable {
            c.arg("--disable");
        }
        c.arg(name)
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = c
            .spawn()
            .map_err(|_| "cannot start the script".to_string())?;
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(st)) if st.success() => return Ok(()),
                Ok(Some(_)) => return Err("the script failed".into()),
                Ok(None) if start.elapsed() > SCRIPT_TIMEOUT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("the script timed out".into());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => return Err("cannot wait for the script".into()),
            }
        }
    }
}

pub struct Provisioner<R: Runner> {
    pub passwd: PathBuf,
    pub profiles_dir: PathBuf,
    /// Fichier des instants des demandes récentes (dossier d'exécution de root).
    pub rate_file: PathBuf,
    pub limits: Limits,
    pub runner: R,
}

fn count_profiles(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    e.file_type().is_ok_and(|t| t.is_dir())
                        && e.file_name().to_str().is_some_and(valid_name)
                })
                .count()
        })
        .unwrap_or(0)
}

impl<R: Runner> Provisioner<R> {
    /// Lit, filtre, contrôle et enregistre le débit, sous verrou (les demandes sont des processus distincts).
    fn take_rate(&self, now: u64) -> bool {
        use std::io::{Read, Seek, SeekFrom, Write};
        use std::os::unix::io::AsRawFd;
        let Ok(mut f) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.rate_file)
        else {
            // Pas de compteur : on refuse (échec fermé).
            return false;
        };
        // SAFETY: descripteur valide, drapeau constant ; le verrou tombe à la fermeture du fichier.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return false;
        }
        let mut text = String::new();
        let _ = f.read_to_string(&mut text);
        let mut hist: Vec<u64> = text
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .filter(|t| now.saturating_sub(*t) < RATE_WINDOW_S)
            .collect();
        if !rate_allows(&hist, now, self.limits.max_per_minute) {
            return false;
        }
        hist.push(now);
        let out: String = hist.iter().map(|t| format!("{t}\n")).collect();
        f.seek(SeekFrom::Start(0)).is_ok()
            && f.set_len(0).is_ok()
            && f.write_all(out.as_bytes()).is_ok()
    }

    /// Une demande (la ligne reçue) -> la réponse JSON (`{"ok":true}` ou `{"ok":false,"error":"<code>"}`).
    pub fn handle(&self, line: &[u8], now: u64) -> Value {
        let fail = |code: &str| json!({"ok": false, "error": code});
        let (op, name) = match parse_request(line) {
            Ok(r) => r,
            Err(code) => return fail(code),
        };
        let passwd = std::fs::read_to_string(&self.passwd).unwrap_or_default();
        let state = user_state(&passwd, &name, &self.profiles_dir);
        if state == UserState::Foreign {
            return fail("name_taken");
        }
        if op == Op::Disable && state == UserState::Absent {
            return json!({"ok": true});
        }
        if op == Op::Provision
            && state == UserState::Absent
            && count_profiles(&self.profiles_dir) >= self.limits.max_profiles
        {
            return fail("limit_reached");
        }
        if !self.take_rate(now) {
            return fail("rate_limited");
        }
        match self.runner.run(op, &name) {
            Ok(()) => json!({"ok": true}),
            Err(_) => fail("failed"),
        }
    }
}

// ------------------------------------------------------------------ côté serveur

/// Demande un provisionnement (ou une désactivation) au service. Une seule demande, délai borné.
pub async fn request(socket: &Path, op: Op, profile: &str) -> Result<(), String> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    if !valid_name(profile) {
        return Err(format!(
            "profile name `{profile}` cannot have its own tool daemon (a-z, 0-9, _ and -, at most {MAX_NAME} characters, not `default`)"
        ));
    }
    let work = async {
        let mut s = tokio::net::UnixStream::connect(socket)
            .await
            .map_err(|_| "the provisioning service is not reachable".to_string())?;
        let mut line = serde_json::to_vec(&json!({"op": op.as_str(), "profile": profile}))
            .map_err(|e| e.to_string())?;
        line.push(b'\n');
        s.write_all(&line)
            .await
            .map_err(|_| "cannot send the request".to_string())?;
        let mut reply = String::new();
        BufReader::new(s)
            .take(4096)
            .read_line(&mut reply)
            .await
            .map_err(|_| "no answer from the provisioning service".to_string())?;
        let v: Value = serde_json::from_str(reply.trim())
            .map_err(|_| "unreadable answer from the provisioning service".to_string())?;
        if v["ok"] == json!(true) {
            return Ok(());
        }
        Err(match v["error"].as_str().unwrap_or("") {
            "name_taken" => "a Linux user of that name exists and is not ours: refused".to_string(),
            "limit_reached" => {
                "too many profiles have a tool daemon (provisioner limit)".to_string()
            }
            "rate_limited" => "provisioning is rate limited: retry in a minute".to_string(),
            "invalid_name" => "this profile name cannot have its own tool daemon".to_string(),
            _ => "the provisioning failed (see the service's journal)".to_string(),
        })
    };
    tokio::time::timeout(Duration::from_secs(45), work)
        .await
        .map_err(|_| "the provisioning service did not answer in time".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_strict() {
        for ok in ["coder", "a", "my-bot_2", "0abc", &"a".repeat(20)] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in [
            "",
            "default",
            "Coder",
            "-a",
            "_a",
            "a b",
            "a/b",
            "../x",
            "a.b",
            "é",
            "a;rm",
            "a\nb",
            &"a".repeat(21),
            "root ",
        ] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn requests_have_exactly_op_and_profile() {
        assert_eq!(
            parse_request(br#"{"op":"provision","profile":"coder"}"#),
            Ok((Op::Provision, "coder".into()))
        );
        assert_eq!(
            parse_request(br#"{"profile":"a","op":"disable"}"#),
            Ok((Op::Disable, "a".into()))
        );
        for bad in [
            &br#"{"op":"remove","profile":"coder"}"#[..],
            br#"{"op":"provision","profile":"coder","shell":"/bin/sh"}"#,
            br#"{"op":"provision"}"#,
            br#"["provision","coder"]"#,
            br#"{"op":"provision","profile":3}"#,
            b"not json",
            b"",
        ] {
            assert_eq!(
                parse_request(bad),
                Err("bad_request"),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
        assert_eq!(
            parse_request(br#"{"op":"provision","profile":"../etc"}"#),
            Err("invalid_name")
        );
        assert_eq!(parse_request(&vec![b' '; 300]), Err("bad_request"));
    }

    #[test]
    fn only_a_user_we_made_is_ours() {
        let d = Path::new("/var/lib/neo-tools/profiles");
        let ours = "neo-p-coder:x:998:998:neo tool daemon of profile coder:/var/lib/neo-tools/profiles/coder:/usr/sbin/nologin\n";
        assert_eq!(user_state(ours, "coder", d), UserState::Ours);
        assert_eq!(user_state(ours, "writer", d), UserState::Absent);
        for foreign in [
            // un vrai shell
            "neo-p-coder:x:998:998::/var/lib/neo-tools/profiles/coder:/bin/bash\n",
            // un uid d'utilisateur ordinaire
            "neo-p-coder:x:1001:1001::/var/lib/neo-tools/profiles/coder:/usr/sbin/nologin\n",
            // root
            "neo-p-coder:x:0:0::/var/lib/neo-tools/profiles/coder:/usr/sbin/nologin\n",
            // un autre dossier personnel
            "neo-p-coder:x:998:998::/home/coder:/usr/sbin/nologin\n",
        ] {
            assert_eq!(
                user_state(foreign, "coder", d),
                UserState::Foreign,
                "{foreign}"
            );
        }
        assert_eq!(uid_of("neo:x:997:997::/:/sbin/nologin\n", "neo"), Some(997));
        assert_eq!(uid_of("neo:x:997:997::/:/sbin/nologin\n", "nobody"), None);
    }

    #[test]
    fn the_rate_is_a_sliding_minute() {
        let h = [100, 110, 120];
        assert!(rate_allows(&h, 125, 4));
        assert!(!rate_allows(&h, 125, 3));
        assert!(rate_allows(&h, 175, 3), "100 and 110 left the window");
        assert!(rate_allows(&[], 0, 1));
    }
}
