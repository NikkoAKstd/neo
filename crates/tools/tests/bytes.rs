//! `read_bytes` / `write_bytes` du démon, de bout en bout : client du serveur
//! (`bytes_client`) -> socket -> vrai démon (`DaemonRunner`) -> vrais fichiers. Linux seulement
//! (`openat2`).
//!
//! `U:` = cas repris de l'upstream (liste de refus des fichiers sensibles, `test_web_server_fs*`,
//! `hermes_cli/web_routers/files.py`) ; `R:` = propre à neo.
#![cfg(target_os = "linux")]

#[allow(dead_code)]
#[path = "host_roots_cases.rs"]
mod host_roots_cases;

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use neo_core::profile_policy::RootGrant;
use neo_core::roots::{RootMode, RootSpec};
use neo_tools::bytes_client::{read_all, read_chunk, write_all, BytesError, Upload};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::daemon::bytes::{
    LARGE_MAX_BYTES, READ_CHUNK, READ_MAX_BYTES, WRITE_CHUNK, WRITE_MAX_BYTES,
};
use neo_tools::daemon::server::{serve, ServerCaps};
use neo_tools::daemon::workspace::{HostRoots, WorkspaceRoot};
use neo_tools::daemon::DaemonRunner;
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const MIB: u64 = 1024 * 1024;

struct Env {
    tmp: tempfile::TempDir,
    client: Arc<ToolClient>,
    cancel: CancellationToken,
}

fn spec(name: &str, path: &Path, mode: RootMode) -> RootSpec {
    RootSpec {
        name: name.into(),
        path: path.to_str().unwrap().into(),
        mode,
    }
}

impl Env {
    async fn new() -> Env {
        Env::with(200 * MIB, 200 * MIB).await
    }

    async fn with(quota: u64, root_budget: u64) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        for d in ["projects", "docs", "outside"] {
            fs::create_dir(tmp.path().join(d)).unwrap();
        }
        fs::write(tmp.path().join("outside/secret"), b"TOP SECRET").unwrap();
        let ws = tmp.path().join("ws");
        let specs = [
            spec("projects", &tmp.path().join("projects"), RootMode::Rw),
            spec("docs", &tmp.path().join("docs"), RootMode::Ro),
        ];
        let (host, _warnings) = HostRoots::open(&specs, root_budget, Some(&ws));
        let root = Arc::new(
            WorkspaceRoot::open(&ws, quota)
                .unwrap()
                .with_host_roots(host),
        );
        let sock = tmp.path().join("tools.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        tokio::spawn(serve(
            listener,
            Arc::new(DaemonRunner::new(root, ws, None)),
            ServerCaps::default(),
        ));
        let client = Arc::new(ToolClient::connect(&sock, ClientCaps::default()));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !client.is_available() {
            assert!(Instant::now() < deadline, "daemon not reachable");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Env {
            tmp,
            client,
            cancel: CancellationToken::new(),
        }
    }

    fn dir(&self, name: &str) -> std::path::PathBuf {
        self.tmp.path().join(name)
    }

    async fn read(&self, path: &str) -> Result<Vec<u8>, BytesError> {
        read_all(&self.client, "s1", path, None, 20 * MIB, &self.cancel).await
    }

    async fn write(&self, path: &str, data: &[u8]) -> Result<(), BytesError> {
        write_all(&self.client, "s1", path, None, data, &self.cancel).await
    }

    /// Un ordre brut (hors `bytes_client`), pour les messages hostiles.
    async fn raw(&self, tool: &str, args: Value) -> Result<String, String> {
        let (tx, _rx) = mpsc::channel(1);
        self.client
            .exec(
                "s1",
                &format!("raw-{}", rand_id()),
                tool,
                args,
                Limits {
                    timeout_s: 20,
                    max_output: 512 * 1024,
                },
                tx,
            )
            .await
            .map(|o| o.content)
            .map_err(|e| e.to_string())
    }
}

fn rand_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

fn blob(n: usize) -> Vec<u8> {
    // Octets de toutes valeurs (NUL compris), sans motif qui masquerait une tranche perdue.
    (0..n)
        .map(|i| (i.wrapping_mul(2654435761) >> 7) as u8)
        .collect()
}

fn failed(r: Result<impl std::fmt::Debug, BytesError>) -> String {
    match r {
        Err(BytesError::Failed(m)) => m,
        Err(BytesError::TooLarge) => "too large".into(),
        other => panic!("expected a failure, got {other:?}"),
    }
}

// ------------------------------------------------------------------ aller-retour

#[tokio::test]
async fn r_binary_round_trip_small_and_multi_chunk() {
    let env = Env::new().await;
    for n in [
        0usize,
        1,
        WRITE_CHUNK - 1,
        WRITE_CHUNK,
        WRITE_CHUNK + 1,
        3 * WRITE_CHUNK + 17,
    ] {
        let data = blob(n);
        env.write(&format!("img/f{n}.bin"), &data).await.unwrap();
        assert_eq!(
            env.read(&format!("img/f{n}.bin")).await.unwrap(),
            data,
            "{n}"
        );
        // Le fichier est privé (0600) dans l'espace de travail, comme write_file.
        let mode = fs::metadata(env.dir(&format!("ws/s1/img/f{n}.bin")))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
    // READ_CHUNK et WRITE_CHUNK : une tranche tient dans un message de 1 Mio une fois en base64.
    const { assert!(READ_CHUNK / 3 * 4 + 1024 < 1024 * 1024) };
    const { assert!(WRITE_CHUNK / 3 * 4 + 1024 < 1024 * 1024) };
}

#[tokio::test]
async fn r_the_largest_allowed_file_round_trips_and_one_more_byte_is_refused() {
    let env = Env::new().await;
    let data = blob(WRITE_MAX_BYTES as usize);
    env.write("big.bin", &data).await.unwrap();
    assert_eq!(env.read("big.bin").await.unwrap(), data);
    let more = blob(WRITE_MAX_BYTES as usize + 1);
    assert!(matches!(
        env.write("bigger.bin", &more).await,
        Err(BytesError::TooLarge)
    ));
    assert!(!env.dir("ws/s1/bigger.bin").exists());
    // Même un envoi qui annonce plus que le maximum est refusé par le démon.
    let r = env
        .raw(
            "write_bytes",
            json!({"path": "x", "data": "", "total": LARGE_MAX_BYTES + 1, "upload": "u1"}),
        )
        .await;
    assert!(r.unwrap_err().contains("too large"));
    // Au-delà de 10 Mio, un fichier d'un coup (sans `upload`) est refusé aussi.
    let r = env
        .raw(
            "write_bytes",
            json!({"path": "x", "data": "", "total": WRITE_MAX_BYTES + 1}),
        )
        .await;
    assert!(r.unwrap_err().contains("too large"));
}

#[tokio::test]
async fn r_a_large_media_file_is_written_by_slices_and_read_back_by_slices() {
    let env = Env::new().await;
    let data = blob(12 * MIB as usize + 123);
    let mut up = Upload::new(&env.client, "s1", "clip.webm", data.len() as u64).unwrap();
    for part in data.chunks(WRITE_CHUNK) {
        assert!(!up.complete());
        up.send(part, &env.cancel).await.unwrap();
    }
    assert!(up.complete());
    assert_eq!(fs::read(env.dir("ws/s1/clip.webm")).unwrap(), data);
    // Lecture en flux : la tranche rend la taille, les octets et la fin.
    let mut got = Vec::new();
    loop {
        let c = read_chunk(
            &env.client,
            "s1",
            "clip.webm",
            got.len() as u64,
            50 * MIB,
            &env.cancel,
        )
        .await
        .unwrap();
        assert_eq!(c.size, data.len() as u64);
        got.extend_from_slice(&c.data);
        if c.eof {
            break;
        }
    }
    assert_eq!(got, data);
    // La borne du serveur (`media.studio.max_mb`) est respectée, et la lecture classique garde ses 20 Mio.
    let r = read_chunk(&env.client, "s1", "clip.webm", 0, 5 * MIB, &env.cancel).await;
    assert!(matches!(r, Err(BytesError::TooLarge)));
    let f = fs::File::create(env.dir("ws/s1/huge")).unwrap();
    f.set_len(READ_MAX_BYTES + 1).unwrap();
    assert!(matches!(env.read("huge").await, Err(BytesError::TooLarge)));
    assert!(
        read_chunk(&env.client, "s1", "huge", 0, 100 * MIB, &env.cancel)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn r_only_one_large_upload_runs_at_a_time_and_a_wrong_order_is_refused() {
    let env = Env::new().await;
    let total = 11 * MIB;
    let part = blob(WRITE_CHUNK);
    let mut a = Upload::new(&env.client, "s1", "a.webm", total).unwrap();
    a.send(&part, &env.cancel).await.unwrap();
    let mut b = Upload::new(&env.client, "s1", "b.webm", total).unwrap();
    let e = b.send(&part, &env.cancel).await.unwrap_err();
    assert!(e.to_string().contains("too many uploads"), "{e}");
    assert!(Upload::new(&env.client, "s1", "c.webm", 0).is_err());
    assert!(Upload::new(&env.client, "s1", "c.webm", LARGE_MAX_BYTES + 1).is_err());
    assert!(!env.dir("ws/s1/b.webm").exists());
}

#[tokio::test]
async fn r_a_file_over_the_read_limit_is_refused_before_any_byte_moves() {
    let env = Env::new().await;
    let big = env.dir("ws/s1/big");
    fs::create_dir_all(env.dir("ws/s1")).unwrap();
    // Fichier creux : pas de disque consommé.
    let f = fs::File::create(&big).unwrap();
    f.set_len(READ_MAX_BYTES + 1).unwrap();
    assert!(matches!(env.read("big").await, Err(BytesError::TooLarge)));
    // La borne du serveur est plus stricte que celle du démon.
    let f = fs::File::create(env.dir("ws/s1/mid")).unwrap();
    f.set_len(2 * MIB).unwrap();
    let r = read_all(&env.client, "s1", "mid", None, MIB, &env.cancel).await;
    assert!(matches!(r, Err(BytesError::TooLarge)));
}

// ------------------------------------------------------------------ atomicité des envois

#[tokio::test]
async fn r_a_chunked_write_is_invisible_until_the_last_chunk() {
    let env = Env::new().await;
    let data = blob(2 * WRITE_CHUNK + 5);
    let b64 = |d: &[u8]| {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(d)
    };
    let send = |offset: usize, end: usize| {
        env.raw(
            "write_bytes",
            json!({"path": "a.bin", "data": b64(&data[offset..end]), "total": data.len(),
                   "offset": offset, "upload": "up1"}),
        )
    };
    let r = send(0, WRITE_CHUNK).await.unwrap();
    assert!(r.contains("\"done\":false"), "{r}");
    assert!(!env.dir("ws/s1/a.bin").exists());
    send(WRITE_CHUNK, 2 * WRITE_CHUNK).await.unwrap();
    assert!(!env.dir("ws/s1/a.bin").exists());
    let r = send(2 * WRITE_CHUNK, data.len()).await.unwrap();
    assert!(r.contains("\"done\":true"), "{r}");
    assert_eq!(fs::read(env.dir("ws/s1/a.bin")).unwrap(), data);
    // Aucun reste temporaire.
    let names: Vec<_> = fs::read_dir(env.dir("ws/s1"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["a.bin"]);
}

#[tokio::test]
async fn r_out_of_order_unknown_and_excess_chunks_are_refused_and_leave_nothing() {
    let env = Env::new().await;
    let b64 = |n: usize| {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(vec![7u8; n])
    };
    // Une tranche qui ne commence pas à 0 pour un envoi inconnu.
    let e = env
        .raw(
            "write_bytes",
            json!({"path": "b.bin", "data": b64(10), "total": 30, "offset": 10, "upload": "u9"}),
        )
        .await
        .unwrap_err();
    assert!(e.contains("unknown or expired upload"), "{e}");
    // Dans le désordre.
    env.raw(
        "write_bytes",
        json!({"path": "b.bin", "data": b64(10), "total": 30, "offset": 0, "upload": "u2"}),
    )
    .await
    .unwrap();
    let e = env
        .raw(
            "write_bytes",
            json!({"path": "b.bin", "data": b64(10), "total": 30, "offset": 20, "upload": "u2"}),
        )
        .await
        .unwrap_err();
    assert!(e.contains("in order"), "{e}");
    // L'envoi est abandonné : la suite « correcte » n'a plus d'envoi.
    let e = env
        .raw(
            "write_bytes",
            json!({"path": "b.bin", "data": b64(10), "total": 30, "offset": 10, "upload": "u2"}),
        )
        .await
        .unwrap_err();
    assert!(e.contains("unknown or expired upload"), "{e}");
    // Plus d'octets que `total`.
    env.raw(
        "write_bytes",
        json!({"path": "b.bin", "data": b64(10), "total": 15, "offset": 0, "upload": "u3"}),
    )
    .await
    .unwrap();
    let e = env
        .raw(
            "write_bytes",
            json!({"path": "b.bin", "data": b64(10), "total": 15, "offset": 10, "upload": "u3"}),
        )
        .await
        .unwrap_err();
    assert!(e.contains("more bytes"), "{e}");
    // Sans `upload`, `data` doit être le fichier entier.
    let e = env
        .raw(
            "write_bytes",
            json!({"path": "b.bin", "data": b64(10), "total": 30}),
        )
        .await
        .unwrap_err();
    assert!(e.contains("whole file"), "{e}");
    assert!(!env.dir("ws/s1/b.bin").exists());
}

#[tokio::test]
async fn r_at_most_four_uploads_run_at_once() {
    let env = Env::new().await;
    let b64 = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode([1u8; 10])
    };
    for i in 0..4 {
        env.raw(
            "write_bytes",
            json!({"path": format!("p{i}"), "data": b64, "total": 30, "upload": format!("id{i}")}),
        )
        .await
        .unwrap();
    }
    let e = env
        .raw(
            "write_bytes",
            json!({"path": "p5", "data": b64, "total": 30, "upload": "id5"}),
        )
        .await
        .unwrap_err();
    assert!(e.contains("too many uploads"), "{e}");
    // Un envoi qui continue n'est pas compté deux fois.
    env.raw(
        "write_bytes",
        json!({"path": "p0", "data": b64, "total": 30, "offset": 10, "upload": "id0"}),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn r_hostile_arguments_are_refused() {
    let env = Env::new().await;
    for args in [
        json!({"path": "x", "data": "!!!notbase64", "total": 3}),
        json!({"path": "x", "data": "AAAA", "total": 3, "extra": 1}),
        json!({"path": "x", "data": "AAAA", "total": 3, "upload": "bad id"}),
        json!({"path": "x", "data": "A".repeat(WRITE_CHUNK), "total": 3}),
        json!({"path": "x", "total": 3}),
        json!({"path": "x", "data": "AAAA", "total": 3, "hroots": "nope"}),
    ] {
        assert!(
            env.raw("write_bytes", args.clone()).await.is_err(),
            "{args}"
        );
    }
    assert!(env
        .raw("read_bytes", json!({"path": "x", "extra": 1}))
        .await
        .is_err());
    // Un NUL dans le chemin, un chemin absolu, `..` au-dessus de la racine.
    for p in [
        "a\0b",
        "/etc/passwd",
        "../outside/secret",
        "a/../../outside/secret",
    ] {
        assert!(
            env.raw("read_bytes", json!({"path": p})).await.is_err(),
            "{p:?}"
        );
        assert!(
            env.raw(
                "write_bytes",
                json!({"path": p, "data": "AAAA", "total": 3})
            )
            .await
            .is_err(),
            "{p:?}"
        );
    }
    assert_eq!(fs::read(env.dir("outside/secret")).unwrap(), b"TOP SECRET");
}

// ------------------------------------------------------------------ confinement (workspace)

#[tokio::test]
async fn r_links_special_files_and_directories_are_refused_in_the_workspace() {
    let env = Env::new().await;
    let ws = env.dir("ws/s1");
    fs::create_dir_all(&ws).unwrap();
    // Lien symbolique vers l'extérieur : jamais suivi (openat2 BENEATH).
    symlink(env.dir("outside/secret"), ws.join("link")).unwrap();
    assert!(env.read("link").await.is_err());
    symlink(env.dir("outside"), ws.join("dirlink")).unwrap();
    assert!(env.read("dirlink/secret").await.is_err());
    // Ecrire « à travers » un lien ne touche pas la cible : le fichier est remplacé, pas suivi.
    let before = fs::read(env.dir("outside/secret")).unwrap();
    let _ = env.write("link", b"overwritten").await;
    assert_eq!(fs::read(env.dir("outside/secret")).unwrap(), before);
    // Lien dur : refusé en lecture.
    fs::write(ws.join("h1"), b"x").unwrap();
    fs::hard_link(ws.join("h1"), ws.join("h2")).unwrap();
    assert!(env.read("h2").await.is_err());
    // Répertoire, fifo.
    fs::create_dir(ws.join("d")).unwrap();
    assert!(env.read("d").await.is_err());
    let fifo = std::ffi::CString::new(ws.join("fifo").to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    assert!(env.read("fifo").await.is_err());
    // Le fifo n'a pas bloqué le démon.
    env.write("after.bin", b"ok").await.unwrap();
}

#[tokio::test]
async fn r_the_workspace_quota_applies_to_bytes() {
    let env = Env::with(100 * 1024, 200 * MIB).await;
    env.write("a.bin", &blob(60 * 1024)).await.unwrap();
    let m = failed(env.write("b.bin", &blob(60 * 1024)).await);
    assert!(m.contains("quota"), "{m}");
    assert!(!env.dir("ws/s1/b.bin").exists());
    // Remplacer le fichier existant par un plus petit passe (le quota compte la différence).
    env.write("a.bin", &blob(10 * 1024)).await.unwrap();
    env.write("b.bin", &blob(60 * 1024)).await.unwrap();
}

// ------------------------------------------------------------------ racines de l'hôte

#[tokio::test]
async fn u_sensitive_host_paths_are_refused_for_read_and_write() {
    let env = Env::new().await;
    let base = env.dir("projects");
    for (origin, rel) in host_roots_cases::PORTED {
        // Le fichier existe vraiment : c'est la liste de refus qui doit répondre, pas « absent ».
        let p = base.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, b"SECRET").unwrap();
        let virt = format!("@projects/{rel}");
        match env.read(&virt).await {
            Err(BytesError::Failed(m)) => assert!(m.contains("sensitive"), "{origin} {rel}: {m}"),
            other => panic!("{origin} {rel}: {other:?}"),
        }
        let m = failed(env.write(&virt, b"EVIL").await);
        assert!(m.contains("sensitive"), "{origin} {rel}: {m}");
        assert_eq!(fs::read(&p).unwrap(), b"SECRET", "{origin} {rel}");
    }
}

#[tokio::test]
async fn r_host_roots_follow_no_link_and_honour_ro() {
    let env = Env::new().await;
    let projects = env.dir("projects");
    // Un lien (même vers un fichier du même dossier) n'est jamais suivi sur une racine.
    fs::write(projects.join("real.txt"), b"R").unwrap();
    symlink(projects.join("real.txt"), projects.join("ln")).unwrap();
    symlink(env.dir("outside/secret"), projects.join("out")).unwrap();
    assert!(env.read("@projects/ln").await.is_err());
    assert!(env.read("@projects/out").await.is_err());
    // `..` ne sort pas.
    assert!(env.read("@projects/../outside/secret").await.is_err());
    // Lecture et écriture normales.
    env.write("@projects/sub/x.png", b"\x89PNG-ish")
        .await
        .unwrap();
    assert_eq!(
        env.read("@projects/sub/x.png").await.unwrap(),
        b"\x89PNG-ish"
    );
    assert_eq!(
        fs::metadata(projects.join("sub/x.png"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o660
    );
    // Racine `ro` : lecture permise, écriture refusée, dossier non créé.
    fs::write(env.dir("docs/readme.md"), b"docs").unwrap();
    assert_eq!(env.read("@docs/readme.md").await.unwrap(), b"docs");
    let m = failed(env.write("@docs/new/x.bin", b"x").await);
    assert!(m.contains("read-only"), "{m}");
    assert!(!env.dir("docs/new").exists());
    // Un envoi par tranches vers une racine `ro` est refusé dès la première tranche.
    let m = failed(env.write("@docs/big.bin", &blob(WRITE_CHUNK * 2)).await);
    assert!(m.contains("read-only"), "{m}");
}

#[tokio::test]
async fn r_the_hourly_write_budget_of_a_root_applies_to_bytes() {
    let env = Env::with(200 * MIB, 100 * 1024).await;
    env.write("@projects/a.bin", &blob(60 * 1024))
        .await
        .unwrap();
    let m = failed(env.write("@projects/b.bin", &blob(60 * 1024)).await);
    assert!(m.contains("budget"), "{m}");
}

#[tokio::test]
async fn r_grants_narrow_the_roots_a_call_may_reach() {
    let env = Env::new().await;
    fs::write(env.dir("projects/p.txt"), b"P").unwrap();
    fs::write(env.dir("docs/d.txt"), b"D").unwrap();
    let only_docs = Some(vec![RootGrant {
        name: "docs".into(),
        mode: RootMode::Ro,
    }]);
    // Racine non accordée : aucune indication qu'elle existe.
    let r = read_all(
        &env.client,
        "s1",
        "@projects/p.txt",
        only_docs.clone(),
        MIB,
        &env.cancel,
    )
    .await;
    assert!(failed(r).contains("no such file"));
    let r = read_all(
        &env.client,
        "s1",
        "@docs/d.txt",
        only_docs.clone(),
        MIB,
        &env.cancel,
    )
    .await;
    assert_eq!(r.unwrap(), b"D");
    // Accordée `ro` sur une racine `rw` du démon : écriture refusée.
    let granted_ro = Some(vec![RootGrant {
        name: "projects".into(),
        mode: RootMode::Ro,
    }]);
    let r = write_all(
        &env.client,
        "s1",
        "@projects/n.bin",
        granted_ro,
        b"x",
        &env.cancel,
    )
    .await;
    assert!(failed(r).contains("read-only"));
    assert!(!env.dir("projects/n.bin").exists());
}

#[tokio::test]
async fn r_a_cancelled_call_sends_nothing() {
    let env = Env::new().await;
    env.cancel.cancel();
    assert!(env.write("c.bin", b"x").await.is_err());
    assert!(!env.dir("ws/s1/c.bin").exists());
}

#[tokio::test]
async fn r_bytes_orders_are_not_offered_by_the_file_tools_nor_listed() {
    // Les ordres existent côté démon mais ne sont pas des outils fichiers du modèle : l'ancien
    // chemin d'exécution des outils fichiers les refuse.
    use neo_tools::daemon::files::run_file_tool;
    use neo_tools::daemon::workspace::Stop;
    let tmp = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(&tmp.path().join("ws"), 10 * MIB).unwrap();
    for t in ["read_bytes", "write_bytes"] {
        let o = run_file_tool(&root, "s1", t, json!({"path": "a"}), 1024, &Stop::none());
        assert!(!o.ok && o.content == "unknown tool");
    }
}
