//! `web_fetch` without the tool daemon: this process reads the page itself. Same name, arguments, limits and
//! output as the daemon's, and the same client: public addresses only, ports 80 and 443, every hop of a redirect
//! judged again, the site policy (`web.policy`) included.

use std::sync::Arc;

use neo_core::site_policy::SitePolicy;
use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::Value;

use crate::daemon::server::clamp;
use crate::daemon::web::fetch::{fetch_with, Policy, SystemResolver};
use crate::proxy::{self, Kind};
use crate::wire::Limits;

pub const NAME: &str = "web_fetch";

pub struct WebFetchTool {
    policy: Policy,
}

impl WebFetchTool {
    /// `site`: `web.policy`; `None` or empty: any public site.
    pub fn new(site: Option<Arc<SitePolicy>>) -> WebFetchTool {
        WebFetchTool::with_policy(Policy::strict().with_site(site))
    }

    /// Any policy, for tests with a local server.
    #[doc(hidden)]
    pub fn with_policy(policy: Policy) -> WebFetchTool {
        WebFetchTool { policy }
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

    /// Reading a public page asks nothing, as with the daemon.
    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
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
