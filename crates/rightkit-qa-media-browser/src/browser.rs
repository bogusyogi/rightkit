//! Chrome target (feature `browser`) through `rightkit-browser`: real CDP input,
//! headless by default, audio muted, temporary profile inside the run workspace.
//!
//! `rightkit-browser` blocks loopback by default (SSRF policy). A test that drives its own dev
//! server opts in per origin with [`allow_loopback_origin`] (or [`BrowserTarget::launch_for_origins`],
//! or the `allow_loopback` parameter of the `browser_launch` step): only that scheme, loopback host
//! and port are let through, through the policy's allow callback. Every other loopback port, private
//! range and the link-local/metadata hard block stay enforced; the policy is never made unrestricted.
use crate::util::{err, Error, Result};
use rightkit_browser::{
    AddressClass, BrowserPage, BrowserRequest, BrowserSession, LaunchOptions, NetworkPolicy,
    PolicyDecision, Target,
};
use std::future::Future;
use std::sync::Arc;

/// One loopback origin a test may reach: `scheme://host:port`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopbackOrigin {
    /// `http` or `https`; the matching websocket scheme (`ws`/`wss`, dev-server HMR) is allowed too.
    pub scheme: String,
    /// Normalized loopback host: `localhost`, `*.localhost`, `127.x.y.z` or `::1`.
    pub host: String,
    pub port: u16,
}

impl LoopbackOrigin {
    /// Parse `http://127.0.0.1:5173` (a trailing path is ignored). The host must be loopback.
    pub fn parse(origin: &str) -> Result<Self> {
        // Read by the `url` crate, as the browser reads it.
        if origin.chars().any(|c| c.is_control() || c == '\\') {
            return err(format!("origin '{origin}' cannot be read"));
        }
        let url = url::Url::parse(origin)
            .map_err(|e| Error(format!("origin '{origin}' cannot be read: {e}")))?;
        let scheme = url.scheme().to_string();
        if !matches!(scheme.as_str(), "http" | "https") {
            return err(format!("origin '{origin}': scheme must be http or https"));
        }
        if !origin
            .get(scheme.len()..)
            .is_some_and(|rest| rest.starts_with("://"))
        {
            return err(format!("origin '{origin}' has no scheme"));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return err(format!("origin '{origin}' must not carry credentials"));
        }
        let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default()) else {
            return err(format!("origin '{origin}' has no host"));
        };
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let loopback = host == "localhost"
            || host.ends_with(".localhost")
            || host
                .parse::<std::net::IpAddr>()
                .map(|ip| ip.is_loopback())
                .unwrap_or(false);
        if !loopback {
            return err(format!(
                "origin '{origin}' is not a loopback host; only loopback dev servers can be allowed this way"
            ));
        }
        Ok(Self { scheme, host, port })
    }

    /// Whether a request the browser is about to make targets exactly this origin.
    pub fn matches(&self, r: &BrowserRequest) -> bool {
        let ws = if self.scheme == "https" { "wss" } else { "ws" };
        (r.scheme == self.scheme || r.scheme == ws)
            && r.host == self.host
            && r.port == Some(self.port)
            && r.class == Some(AddressClass::Loopback)
            && !r.addresses.is_empty()
            && r.addresses.iter().all(|ip| ip.is_loopback())
    }
}

/// `policy` plus an explicit allowance for one loopback origin. Requests to that origin are
/// allowed; everything else is decided by the previous allow callback (if any) and then the
/// policy's defaults, so several origins can be chained.
pub fn allow_loopback_origin(policy: NetworkPolicy, origin: &str) -> Result<NetworkPolicy> {
    let o = LoopbackOrigin::parse(origin)?;
    let prev = policy.allow_request.clone();
    Ok(policy.allow_with(move |r: &BrowserRequest| {
        if o.matches(r) {
            PolicyDecision::Allow
        } else {
            prev.as_ref()
                .map(|p| p(r))
                .unwrap_or(PolicyDecision::Default)
        }
    }))
}

pub struct BrowserTarget {
    rt: tokio::runtime::Runtime,
    session: Option<BrowserSession>,
    page: Option<Arc<BrowserPage>>,
}

impl BrowserTarget {
    /// Default policy (loopback blocked).
    pub fn launch(headed: bool, viewport: (u32, u32)) -> Result<Self> {
        Self::launch_for_origins(headed, viewport, &[])
    }

    /// Default policy plus an explicit allowance for each loopback `origins` entry
    /// (e.g. `["http://127.0.0.1:5173"]` for a Vite dev server).
    pub fn launch_for_origins(
        headed: bool,
        viewport: (u32, u32),
        origins: &[&str],
    ) -> Result<Self> {
        let mut network = NetworkPolicy::default();
        for o in origins {
            network = allow_loopback_origin(network, o)?;
        }
        let mut opts = LaunchOptions {
            mute_audio: true,
            viewport,
            network,
            ..Default::default()
        };
        if headed {
            opts = opts.headed();
        }
        Self::launch_with(opts)
    }

    /// Full control over launch options (profile, Chrome path, admission hook, policy).
    /// Launch uses Chrome for Testing unless `opts` names a binary or opts into the system browser.
    pub fn launch_with(opts: LaunchOptions) -> Result<Self> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let session = rt
            .block_on(BrowserSession::launch(opts))
            .map_err(|e| Error(e.to_string()))?;
        let page = rt
            .block_on(session.new_page("about:blank"))
            .map_err(|e| Error(e.to_string()))?;
        Ok(Self {
            rt,
            session: Some(session),
            page: Some(page),
        })
    }

    /// Graceful close: CDP `Browser.close`, SIGTERM, SIGKILL last (bounded waits), then the
    /// temporary profile is removed.
    pub fn stop(&mut self) {
        self.page.take();
        if let Some(s) = self.session.take() {
            self.rt.block_on(s.shutdown());
            drop(s);
        }
    }

    /// The page opened at launch (for Rust tests that drive `rightkit-browser` directly).
    pub fn page(&self) -> Result<&Arc<BrowserPage>> {
        self.page
            .as_ref()
            .ok_or_else(|| Error("no browser launched; add a browser_launch step".into()))
    }

    pub fn session(&self) -> Option<&BrowserSession> {
        self.session.as_ref()
    }

    /// Run a `rightkit-browser` future on this target's runtime.
    pub fn block_on<F: Future>(&self, f: F) -> F::Output {
        self.rt.block_on(f)
    }

    /// Navigate the launch page; a policy denial is an error naming the reason.
    pub fn goto(&self, url: &str) -> Result<()> {
        self.rt
            .block_on(self.page()?.goto(url))
            .map_err(|e| Error(e.to_string()))
    }
}
