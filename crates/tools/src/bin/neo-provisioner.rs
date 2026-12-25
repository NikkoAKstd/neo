//! `neo-provisioner` : le petit service ROOT qui crée l'utilisateur et la socket du démon d'outils d'un
//! profil (docs/fr/contributing/notes/workspaces.md ; règles et garde-fous : `neo_tools::provision`).
//!
//! Lancé par systemd à chaque connexion (`neo-provisioner.socket`, `Accept=yes`) : la connexion est l'entrée
//! ET la sortie standard. Une demande par processus. Il vérifie que le pair est l'utilisateur du serveur
//! (`SO_PEERCRED`), lit UNE ligne bornée, répond UNE ligne, et sort.
//!
//!   neo-provisioner --allow-user neo [--script /usr/local/bin/neo-provision-profile]
//!                      [--max-profiles 32] [--max-per-minute 10]
//!
//! Options d'essai (jamais dans l'unité) : `--passwd FICHIER`, `--profiles-dir DOSSIER`, `--rate-file FICHIER`.

#[cfg(target_os = "linux")]
fn main() {
    use std::io::{Read, Write};
    use std::os::unix::io::FromRawFd;
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::time::Duration;

    use neo_tools::provision::{uid_of, Limits, Provisioner, ScriptRunner, MAX_REQUEST_BYTES};

    fn die(msg: &str) -> ! {
        eprintln!("neo-provisioner: {msg}");
        std::process::exit(2);
    }

    let mut allow = None;
    let mut script = PathBuf::from("/usr/local/bin/neo-provision-profile");
    let mut passwd = PathBuf::from("/etc/passwd");
    let mut profiles = PathBuf::from("/var/lib/neo-tools/profiles");
    let mut rate = PathBuf::from("/run/neo-provisioner/rate");
    let mut limits = Limits::default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let v = args
            .next()
            .unwrap_or_else(|| die(&format!("{a} needs a value")));
        match a.as_str() {
            "--allow-user" => allow = Some(v),
            "--script" => script = PathBuf::from(v),
            "--passwd" => passwd = PathBuf::from(v),
            "--profiles-dir" => profiles = PathBuf::from(v),
            "--rate-file" => rate = PathBuf::from(v),
            "--max-profiles" => {
                limits.max_profiles = v
                    .parse()
                    .unwrap_or_else(|_| die("--max-profiles: a number"))
            }
            "--max-per-minute" => {
                limits.max_per_minute = v
                    .parse()
                    .unwrap_or_else(|_| die("--max-per-minute: a number"))
            }
            _ => die(&format!("unexpected argument {a}")),
        }
    }
    let allow = allow.unwrap_or_else(|| die("--allow-user is required"));

    // La connexion est le descripteur 0 (et 1) : socket Unix donnée par systemd (Accept=yes).
    // SAFETY: systemd donne un descripteur de socket ouvert en 0 ; `from_raw_fd` en prend la propriété
    // une seule fois et on ne s'en sert plus par ailleurs.
    let sock = unsafe { UnixStream::from_raw_fd(0) };

    // Le pair : l'utilisateur du serveur, et personne d'autre (en plus des droits de la socket).
    let text = std::fs::read_to_string(&passwd).unwrap_or_default();
    let Some(want) = uid_of(&text, &allow) else {
        die("the allowed user is unknown")
    };
    let mut cred = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` et `len` ont la taille attendue ; `sock` est un descripteur valide.
    let rc = unsafe {
        use std::os::unix::io::AsRawFd;
        libc::getsockopt(
            sock.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if rc != 0 || cred.uid != want {
        die("peer refused");
    }

    // UNE ligne, bornée, avec un délai.
    let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut one = [0u8; 1];
    let mut rd = &sock;
    while buf.len() <= MAX_REQUEST_BYTES {
        match rd.read(&mut one) {
            Ok(1) if one[0] == b'\n' => break,
            Ok(1) => buf.push(one[0]),
            _ => break,
        }
    }

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let p = Provisioner {
        passwd,
        profiles_dir: profiles,
        rate_file: rate,
        limits,
        runner: ScriptRunner { script },
    };
    let reply = p.handle(&buf, now);
    // Seule la décision est journalisée (jamais le contenu de la demande brute).
    eprintln!(
        "neo-provisioner: {}",
        if reply["ok"] == true {
            "ok"
        } else {
            "refused or failed"
        }
    );
    let mut out = &sock;
    let _ = out.write_all(format!("{reply}\n").as_bytes());
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("neo-provisioner: Linux only (SO_PEERCRED, systemd)");
    std::process::exit(2);
}
