//! `web_fetch` without the tool daemon: this process reads the page itself. Same name, arguments, limits and
//! output as the daemon's, and the same client: public addresses only, ports 80 and 443, every hop of a redirect
//! judged again, the site policy (`web.policy`) included.
//!
//! An address can carry data out, and nothing isolates the agent here: the person approves each site before anything
//! leaves, name resolution included, and a redirection does not leave the site. A list of allowed sites
//! (`web.policy.allow`) is that approval, given once.

use std::sync::Arc;

use neo_core::site_policy::SitePolicy;
use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::Value;

use crate::daemon::server::clamp;
use crate::daemon::web::fetch::{fetch_with, site_of, Policy, SystemResolver};
use crate::proxy::{self, Kind};
use crate::wire::Limits;

pub const NAME: &str = "web_fetch";

pub struct WebFetchTool {
    policy: Policy,
    /// The person approves each site; no list of theirs says which ones are fine.
    asks: bool,
}

impl WebFetchTool {
    /// `site`: `web.policy`; `None` or empty: any public site.
    pub fn new(site: Option<Arc<SitePolicy>>) -> WebFetchTool {
        let listed = site.as_ref().is_some_and(|p| p.has_allow_list());
        let policy = Policy::strict().with_site(site);
        WebFetchTool {
            policy: if listed { policy } else { policy.staying() },
            asks: !listed,
        }
    }

    /// Any policy, for tests with a local server.
    #[doc(hidden)]
    pub fn with_policy(policy: Policy) -> WebFetchTool {
        WebFetchTool {
            policy: policy.staying(),
            asks: true,
        }
    }
}

#[async_trait::async_trait]
impl Tool for WebFetchTool {
    fn name(&self) -> &str {
        NAME
    }

    fn schema(&self) -> Value {
        proxy::schema_of(Kind::WebFetch, NAME, false, None, false)
    }

    /// One card per site. None for an address that is refused anyway, before any request.
    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        if !self.asks {
            return None;
        }
        let url = self.policy.admits(args["url"].as_str()?)?;
        let site = site_of(&url)?;
        Some(ApprovalSpec {
            command: format!("{NAME} {url}"),
            description: format!("read a page of {site} (this address is sent to that site)"),
            pattern_key: format!("{NAME}:{site}"),
            allow_session: true,
            // For good: `web.policy.allow` or `tools.allow.always`, written by a person.
            allow_permanent: false,
            tainted_by: Vec::new(),
        })
    }

    fn max_output_bytes(&self) -> usize {
        proxy::WEB_MAX_OUTPUT
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        proxy::validate(Kind::WebFetch, &args)?;
        let limits = Limits {
            timeout_s: proxy::WEB_TIMEOUT_S,
            max_output: proxy::WEB_MAX_OUTPUT,
        };
        let url = proxy::str_arg(&args, "url");
        let page = tokio::select! {
            p = fetch_with(url, &limits, &self.policy, &SystemResolver) => p?,
            () = ctx.cancel.cancelled() => return Err("interrupted".into()),
        };
        let (content, cut) = clamp(page.content, limits.max_output);
        Ok(ToolOutput {
            content,
            truncated: page.truncated || cut,
        })
    }
}
