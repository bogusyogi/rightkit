//! Origins and hosts: normalization for duplicate detection, the account-name labels, and the small
//! embedded list of sites that offer two-factor sign-in.

const OFFERS_2FA: &[&str] = &[
    "google.com",
    "github.com",
    "gitlab.com",
    "bitbucket.org",
    "microsoft.com",
    "live.com",
    "office.com",
    "amazon.com",
    "apple.com",
    "icloud.com",
    "facebook.com",
    "instagram.com",
    "x.com",
    "twitter.com",
    "linkedin.com",
    "dropbox.com",
    "paypal.com",
    "stripe.com",
    "cloudflare.com",
    "digitalocean.com",
    "namecheap.com",
    "godaddy.com",
    "reddit.com",
    "discord.com",
    "slack.com",
    "atlassian.com",
    "npmjs.com",
    "pypi.org",
    "docker.com",
    "heroku.com",
    "shopify.com",
    "coinbase.com",
    "binance.com",
    "kraken.com",
    "ebay.com",
    "zoom.us",
    "notion.so",
    "openai.com",
    "anthropic.com",
    "proton.me",
    "fastmail.com",
    "wise.com",
    "robinhood.com",
    "twitch.tv",
    "steampowered.com",
    "epicgames.com",
    "squarespace.com",
    "wordpress.com",
    "vercel.com",
    "netlify.com",
    "fly.io",
    "hetzner.com",
    "ovh.com",
];

/// Lowercased host of an origin or URL: no scheme, userinfo, port, path or trailing dot.
pub(crate) fn host_of(origin: &str) -> String {
    let t = origin.trim();
    let after_scheme = match t.find("://") {
        Some(i) => t.get(i + 3..).unwrap_or(""),
        None => t,
    };
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    host.trim_end_matches('.').to_ascii_lowercase()
}

/// Key for "same site": the host, with a leading `www.` ignored.
pub(crate) fn site_key(origin: &str) -> String {
    let h = host_of(origin);
    match h.strip_prefix("www.") {
        Some(rest) => rest.to_string(),
        None => h,
    }
}

/// The registrable-looking label of a host (`github` for `gist.github.com`), for the account-name check.
pub(crate) fn site_label(origin: &str) -> Option<String> {
    let key = site_key(origin);
    let labels: Vec<&str> = key.split('.').filter(|l| !l.is_empty()).collect();
    let label = match labels.len() {
        0 => return None,
        1 => labels.first().copied()?,
        n => labels.get(n - 2).copied()?,
    };
    if label.len() >= 4 {
        Some(label.to_string())
    } else {
        None
    }
}

pub(crate) fn offers_2fa(origin: &str) -> bool {
    let host = host_of(origin);
    OFFERS_2FA
        .iter()
        .any(|d| host == *d || host.strip_suffix(d).is_some_and(|p| p.ends_with('.')))
}
