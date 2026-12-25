//! `web_fetch`: GET-only HTTP(S) client with an SSRF filter.

pub mod fetch;
pub mod html;
pub mod ssrf;

use serde::Deserialize;

use super::server::{clamp, CallCtx, ExecCall};
use super::Output;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    url: String,
    /// The site policy of the server (`web.policy`), set by the server's proxy tool for every call
    /// (a value written by the model is removed there). Re-normalized here.
    #[serde(default)]
    site_policy: Option<SiteArg>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SiteArg {
    #[serde(default)]
    pub(super) deny: Vec<String>,
    #[serde(default)]
    pub(super) allow: Vec<String>,
}

/// Runs a `web_fetch` call. A refusal or failure is an `ok: false` output the
/// model can read; the call stops when the server cancels it.
pub async fn exec(call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
    let args: Args = match serde_json::from_value(call.args) {
        Ok(a) => a,
        Err(e) => return Ok(failure(format!("invalid arguments: {e}"))),
    };
    // A little under the call's limit, so the error is ours and says why.
    let limits = crate::wire::Limits {
        timeout_s: call.limits.timeout_s.saturating_sub(1).max(1),
        max_output: call.limits.max_output,
    };
    // An unusable policy refuses the call (fail closed), it never lifts the rule.
    let site = match args.site_policy {
        Some(a) => match neo_core::site_policy::SitePolicy::new(&a.deny, &a.allow) {
            Ok(p) => Some(std::sync::Arc::new(p)),
            Err(_) => return Ok(failure("refused: the site policy is invalid".into())),
        },
        None => None,
    };
    let policy = fetch::Policy::strict().with_site(site);
    let result = tokio::select! {
        r = fetch::fetch_with(&args.url, &limits, &policy, &fetch::SystemResolver) => r,
        _ = ctx.cancel.cancelled() => Err("interrupted".to_string()),
    };
    Ok(match result {
        Ok(out) => {
            let (content, cut) = clamp(out.content, call.limits.max_output);
            Output {
                ok: true,
                content,
                truncated: out.truncated || cut,
            }
        }
        Err(e) => failure(e),
    })
}

fn failure(message: String) -> Output {
    Output {
        ok: false,
        content: message,
        truncated: false,
    }
}
