//! What an administrator needs to connect a platform from the web interface: the app to give to Slack or Teams, and
//! whether they accept what was pasted, asked before anything is kept.

use std::io::{Cursor, Write};
use std::path::Path;
use std::time::Duration;

use neo_store::chat_config::{SlackSettings, TeamsSettings};
use serde_json::{json, Value};

use super::{slack, teams};

/// Copies of `docs/examples` (the image is built without the documentation).
const SLACK_APP: &str = include_str!("app/slack-app.yaml");
const TEAMS_APP: &str = include_str!("app/manifest.json");
const ICONS: [(&str, &[u8]); 2] = [
    ("color.png", include_bytes!("app/color.png")),
    ("outline.png", include_bytes!("app/outline.png")),
];
/// The whole check, whatever the platform makes neo wait.
const PATIENCE: Duration = Duration::from_secs(30);

/// Not accepted: the field to correct, and why, as a code the interface puts into words.
#[derive(Debug, PartialEq, Eq)]
pub struct Rejected {
    pub field: &'static str,
    pub reason: String,
}

pub fn rejected(field: &'static str, reason: impl Into<String>) -> Rejected {
    Rejected {
        field,
        reason: reason.into(),
    }
}

/// What Slack says of the app: its workspace, and the rights of the manifest it does not have.
#[derive(Debug, PartialEq, Eq)]
pub struct Workspace {
    pub name: String,
    pub missing: Vec<String>,
}

/// The app of Slack, without the comments.
pub fn slack_app() -> String {
    let lines = SLACK_APP.lines().filter(|l| !l.starts_with('#'));
    let bare = lines.map(|l| l.split(" #").next().unwrap_or(l).trim_end());
    bare.map(|l| format!("{l}\n")).collect()
}

/// The rights the app asks for.
pub(super) fn slack_rights() -> Vec<String> {
    let app = slack_app();
    let named = app.lines().filter_map(|l| l.trim().strip_prefix("- "));
    let rights = named.filter(|r| r.contains(':'));
    rights.map(str::to_owned).collect()
}

/// The app of Teams, ready to be uploaded. `now` (seconds) makes its version: Teams only takes a higher one.
pub fn teams_app(app_id: &str, public_url: &str, now: i64) -> std::io::Result<Vec<u8>> {
    let mut m: Value = serde_json::from_str(TEAMS_APP)?;
    m["id"] = json!(app_id);
    m["bots"][0]["botId"] = json!(app_id);
    m["version"] = json!(format!("1.{}.{}", now / 86_400, now % 86_400 / 60));
    m["developer"]["name"] = json!("neo");
    for k in ["websiteUrl", "privacyUrl", "termsOfUseUrl"] {
        m["developer"][k] = json!(public_url);
    }
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    let mut put = |name: &str, data: &[u8]| {
        zip.start_file(name, opts).map_err(std::io::Error::other)?;
        zip.write_all(data)
    };
    put("manifest.json", &serde_json::to_vec_pretty(&m)?)?;
    for (name, data) in ICONS {
        put(name, data)?;
    }
    let done = zip.finish().map_err(std::io::Error::other)?;
    Ok(done.into_inner())
}

/// Asks Slack about the two tokens. Nothing is posted, no connection is opened.
pub async fn check_slack(
    cfg: &SlackSettings,
    home: &Path,
    app_token: &str,
    bot_token: &str,
) -> Result<Workspace, Rejected> {
    if !app_token.starts_with("xapp-") {
        return Err(rejected("app_token", "kind_app"));
    }
    if !bot_token.starts_with("xoxb-") {
        return Err(rejected("bot_token", "kind_bot"));
    }
    let slack = slack::Slack::new(cfg, home);
    let asked = slack.check(app_token, bot_token);
    let late = |_| rejected("bot_token", "unreachable");
    tokio::time::timeout(PATIENCE, asked).await.map_err(late)?
}

/// Asks Microsoft for a token with the ids and the secret, or with the pod's identity when the
/// secret is empty.
pub async fn check_teams(cfg: &TeamsSettings, home: &Path, secret: &str) -> Result<(), Rejected> {
    let teams = teams::Teams::new(cfg, home);
    let proof = teams
        .proof(Some(secret.to_owned()))
        .map_err(|why| rejected("secret", code_of(&why)))?;
    let got = tokio::time::timeout(PATIENCE, teams.ask_token(&proof)).await;
    let why = match got {
        Ok(Ok(_)) => return Ok(()),
        Ok(Err((why, _))) => why,
        Err(_) => "unreachable".to_owned(),
    };
    let field = match why.as_str() {
        "AADSTS700016" => "app_id",
        "AADSTS90002" => "tenant_id",
        _ => "secret",
    };
    Err(rejected(field, why))
}

/// The code of a failure of [`slack::Slack`], from what is written in the log.
pub(super) fn code_of(why: &str) -> String {
    if why.ends_with("is not set") {
        return "needed".into();
    }
    if why.ends_with("does not answer") {
        return "unreachable".into();
    }
    let after = why.split_once(": ").map_or(why, |(_, a)| a);
    after.split(" (HTTP").next().unwrap_or(after).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_apps_are_those_of_the_documentation() {
        let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/examples");
        let of = |name: &str| std::fs::read(docs.join(name)).unwrap();
        assert_eq!(SLACK_APP.as_bytes(), of("slack-app.yaml"));
        assert_eq!(TEAMS_APP.as_bytes(), of("teams/manifest.json"));
        for (name, data) in ICONS {
            assert_eq!(data, of(&format!("teams/{name}")));
        }
    }

    #[test]
    fn the_app_of_slack_loses_its_comments_and_nothing_else() {
        let kept = |l: &&str| !l.starts_with('#');
        let app = slack_app();
        assert_eq!(app.lines().count(), SLACK_APP.lines().filter(kept).count());
        for (bare, whole) in app.lines().zip(SLACK_APP.lines().filter(kept)) {
            let rest = whole.strip_prefix(bare).unwrap().trim_start();
            assert!(rest.is_empty() || rest.starts_with("# "), "{whole}");
        }
        assert!(!app.contains('#'));
        let rights = slack_rights();
        assert!(
            rights.contains(&"files:read".into()) && rights.len() == 9,
            "{rights:?}"
        );
    }

    #[test]
    fn a_failure_becomes_a_code() {
        for (why, code) in [
            ("auth.test: invalid_auth (HTTP 200)", "invalid_auth"),
            ("auth.test: Slack does not answer", "unreachable"),
            ("the WebSocket does not answer", "unreachable"),
            ("SLACK_APP_TOKEN is not set", "needed"),
            ("the WebSocket was cut", "the WebSocket was cut"),
        ] {
            assert_eq!(code_of(why), code);
        }
    }
}
