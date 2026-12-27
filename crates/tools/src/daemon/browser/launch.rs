//! Starts one Chromium in its own cgroup and in an empty network namespace whose only way out is
//! the filtering proxy ([`super::super::netproxy::Proxy::browser`]). Its own sandbox stays on.

use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use super::super::cgroup::{CgroupLimits, Delegation};
use super::super::confined::{self, Confined, Plan, PrivateDir};
use super::super::netproxy::{self, Proxy};
use super::super::shell::{SHELL_LANG, SHELL_PATH};
use super::cdp::Cdp;

/// Where a system Chromium lives, by order of preference.
const PROGRAMS: [&str; 6] = [
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/usr/bin/google-chrome-stable",
    "/usr/bin/google-chrome",
    "/usr/bin/chrome-headless-shell",
    "/usr/local/bin/chromium",
];

/// One browser: 1 GiB, 512 tasks (Chromium is many processes and threads), two CPUs.
pub const LIMITS: CgroupLimits = CgroupLimits {
    memory_max: 1024 * 1024 * 1024,
    pids_max: 512,
    cpu_percent: 200,
};

/// Prefix of the profile folders, under the daemon's temporary folder.
const PROFILE_PREFIX: &str = "neo-browser-";

/// Chromium's own services, off: it must talk to the pages the agent opens and to nobody else (the
/// password check alone would send a hash of every password typed).
const PREFERENCES: &str = r#"{"credentials_enable_service":false,"credentials_enable_autosignin":false,
"profile":{"password_manager_enabled":false,"password_manager_leak_detection":false},
"autofill":{"enabled":false,"profile_enabled":false,"credit_card_enabled":false},
"safebrowsing":{"enabled":false,"enhanced":false},"signin":{"allowed":false},
"browser":{"enable_spellchecking":false},"spellcheck":{"dictionaries":[],"dictionary":"","use_spelling_service":false},
"search":{"suggest_enabled":false},"alternate_error_pages":{"enabled":false},
"net":{"network_prediction_options":2},"translate":{"enabled":false}}"#;

pub fn find_program() -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    PROGRAMS.iter().map(PathBuf::from).find(|p| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// Removes the profiles a previous daemon left.
pub fn sweep_profiles() {
    confined::sweep(PROFILE_PREFIX);
}

/// The profile of one browser: created empty, removed with it.
fn create_profile(dir: &Path) -> Result<PrivateDir, String> {
    let failed = |e: std::io::Error| format!("cannot create the profile of the browser: {e}");
    let made = PrivateDir::create(dir, PROFILE_PREFIX).map_err(failed)?;
    write_preferences(made.path()).map_err(failed)?;
    Ok(made)
}

/// What a Chromium started on `profile` reads first.
pub(in crate::daemon) fn write_preferences(profile: &Path) -> std::io::Result<()> {
    let default = profile.join("Default");
    std::fs::create_dir_all(&default)?;
    std::fs::write(default.join("Preferences"), PREFERENCES)
}

/// A running Chromium. Dropping it stops every one of its processes, then removes its profile.
pub struct Chromium {
    pub cdp: Cdp,
    confined: Confined,
    _profile: PrivateDir,
}

impl Chromium {
    pub fn out_of_memory(&self) -> bool {
        self.confined.out_of_memory()
    }

    /// Why it could not start, from what it wrote.
    pub fn start_error(&self) -> String {
        if self.out_of_memory() {
            return "the browser ran out of memory".into();
        }
        let text = self.confined.errors();
        if text.contains("No usable sandbox") || text.contains("Failed to move to new namespace") {
            return "the browser could not set up its sandbox: the tool daemon must be allowed to \
                    create user, network and process namespaces (RestrictNamespaces=user net pid, \
                    see deploy/neo-tools.service.d/browser.conf.example)"
                .into();
        }
        format!("the browser did not start ({})", self.confined.last_error())
    }
}

/// The options of every Chromium started here: its own services off, everything through the proxy.
pub(in crate::daemon) fn quiet_arguments(profile: &Path) -> Vec<String> {
    let mut a: Vec<String> = [
        "--no-first-run",
        "--no-default-browser-check",
        "--no-service-autorun",
        "--no-pings",
        "--disable-background-networking",
        "--disable-breakpad",
        "--disable-client-side-phishing-detection",
        "--disable-component-extensions-with-background-pages",
        "--disable-component-update",
        "--disable-default-apps",
        "--disable-dev-shm-usage",
        "--disable-domain-reliability",
        "--disable-extensions",
        "--disable-gpu",
        "--disable-sync",
        "--disable-features=Translate,MediaRouter,OptimizationHints,InterestFeedContentSuggestions,\
         AutofillServerCommunication,CertificateTransparencyComponentUpdater,PasswordLeakDetection,\
         OptimizationGuideModelDownloading,OnDeviceModel,SafeBrowsingRealTimeUrlLookupEnabled,\
         NetworkTimeServiceQuerying,AimEnabled",
        // Google Chrome (not Chromium) asks this address for the accounts of the profile at every start.
        // It refuses to open that port: nothing leaves. The pages of accounts.google.com are unaffected.
        "--gaia-url=http://127.0.0.1:1",
        "--metrics-recording-only",
        "--mute-audio",
        "--password-store=basic",
        "--disk-cache-size=16777216",
        // Every address, the machine's own included, goes to the proxy, which judges it. The empty
        // network namespace is what enforces it.
        "--proxy-bypass-list=<-loopback>",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.push(format!("--proxy-server={}", netproxy::PROXY_URL));
    a.push(format!("--user-data-dir={}", profile.display()));
    a
}

fn arguments(profile: &Path) -> Vec<String> {
    let mut a = quiet_arguments(profile);
    for more in [
        "--headless=new",
        "--remote-debugging-pipe",
        "--window-size=1280,900",
        "about:blank",
    ] {
        a.push(more.into());
    }
    a
}

/// `cgroups: None` runs without a cgroup: tests only, the caller refuses it otherwise.
pub fn start(
    program: &Path,
    profiles: &Path,
    cgroups: Option<&Delegation>,
    proxy: Arc<Proxy>,
) -> Result<Chromium, String> {
    let profile = create_profile(profiles)?;
    let home = std::fs::File::open(profile.path())
        .map_err(|e| format!("cannot open the profile of the browser: {e}"))?;

    // Chromium reads its commands on descriptor 3 and answers on 4: the shell moves the two pipes
    // there, then becomes Chromium.
    let mut command = tokio::process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg("exec \"$0\" \"$@\" 3<&0 4>&1 </dev/null >/dev/null")
        .arg(program)
        .args(arguments(profile.path()))
        .env_clear()
        .env("PATH", SHELL_PATH)
        .env("HOME", profile.path())
        .env("TMPDIR", profile.path())
        .env("LANG", SHELL_LANG)
        .env(neo_core::SANDBOX_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut confined = Confined::start(Plan {
        what: "the browser",
        tag: "web",
        command,
        folder: home.as_fd(),
        cgroups,
        limits: &LIMITS,
        proxy,
    })?;
    let (Some(stdin), Some(stdout)) = (confined.child.stdin.take(), confined.child.stdout.take())
    else {
        return Err("internal error".into());
    };
    Ok(Chromium {
        cdp: Cdp::start(stdin, stdout),
        confined,
        _profile: profile,
    })
}
