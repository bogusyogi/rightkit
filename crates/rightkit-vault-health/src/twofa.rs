//! Origins and hosts: normalization for duplicate detection, the account-name labels, and the versioned list of sites
//! that offer two-factor sign-in. A newer list can be passed in as JSON; nothing here reaches the network.

use thiserror::Error;

/// Version of the embedded list below. A JSON list must carry a larger version to replace it.
pub const BUILTIN_VERSION: u32 = 1;

const BUILTIN_DOMAINS: &[&str] = &[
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

const MAX_LIST_BYTES: usize = 64 * 1024;
const MAX_DOMAINS: usize = 1024;
const MAX_DOMAIN_LEN: usize = 253;
const MAX_LABEL_LEN: usize = 63;

/// Why a site list was refused. Fixed text: nothing from the list is echoed back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SiteListError {
    #[error("the site list is larger than 64 KiB")]
    TooLarge,
    #[error("the site list is not JSON of the expected shape")]
    Malformed,
    #[error("the site list has more than 1024 domains")]
    TooManyDomains,
    #[error("the site list has an empty or invalid domain")]
    InvalidDomain,
    #[error("the site list has no domains")]
    Empty,
    #[error("the site list is not newer than the list in use")]
    NotNewer,
}

/// A versioned list of domains that offer two-factor sign-in. Domains are lowercase and sorted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TwoFactorSites {
    version: u32,
    domains: Vec<String>,
}

impl TwoFactorSites {
    /// The list embedded in this crate.
    pub fn builtin() -> TwoFactorSites {
        let mut domains: Vec<String> = BUILTIN_DOMAINS.iter().map(|d| d.to_string()).collect();
        domains.sort();
        TwoFactorSites {
            version: BUILTIN_VERSION,
            domains,
        }
    }

    /// Parses a complete list from JSON of the form `{"version": 2, "domains": ["example.com"]}`. The input is at most
    /// 64 KiB and 1024 domains; any other key, escape or shape is refused.
    pub fn from_json(json: &str) -> Result<TwoFactorSites, SiteListError> {
        let (version, mut domains) = parse_list(json)?;
        if domains.is_empty() {
            return Err(SiteListError::Empty);
        }
        domains.sort();
        domains.dedup();
        Ok(TwoFactorSites { version, domains })
    }

    /// Parses a list that must be strictly newer than this one and returns it in place of this one. An older or equal
    /// version is refused. The newer list is complete: a domain that it does not name is no longer offered.
    pub fn upgrade_from_json(&self, json: &str) -> Result<TwoFactorSites, SiteListError> {
        let next = TwoFactorSites::from_json(json)?;
        if next.version <= self.version {
            return Err(SiteListError::NotNewer);
        }
        Ok(next)
    }

    /// The version number of this list.
    pub fn version(&self) -> u32 {
        self.version
    }

    /// True when the origin's host is one of the listed domains or a subdomain of one.
    pub fn offers_2fa(&self, origin: &str) -> bool {
        let host = host_of(origin);
        self.domains.iter().any(|d| host_matches(&host, d))
    }
}

/// True when `host` equals `domain` or is a subdomain of it. Both must already be lowercase.
pub(crate) fn host_matches(host: &str, domain: &str) -> bool {
    host == domain || host.strip_suffix(domain).is_some_and(|p| p.ends_with('.'))
}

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

fn validate_domain(raw: &str) -> Result<String, SiteListError> {
    let domain = raw.to_ascii_lowercase();
    let well_formed = !domain.is_empty()
        && domain.len() <= MAX_DOMAIN_LEN
        && domain.contains('.')
        && domain
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= MAX_LABEL_LEN
                && !label.starts_with('-')
                && !label.ends_with('-')
        });
    if well_formed {
        Ok(domain)
    } else {
        Err(SiteListError::InvalidDomain)
    }
}

/// A byte cursor over the list. It accepts only the shape the list uses: no escapes, no nesting, no extra keys.
struct Json<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Json<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) -> Result<(), SiteListError> {
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            Err(SiteListError::Malformed)
        }
    }

    fn string(&mut self) -> Result<&'a str, SiteListError> {
        self.eat(b'"')?;
        let start = self.i;
        loop {
            match self.peek() {
                None => return Err(SiteListError::Malformed),
                Some(b'"') => {
                    let raw = self.b.get(start..self.i).ok_or(SiteListError::Malformed)?;
                    self.i += 1;
                    return std::str::from_utf8(raw).map_err(|_| SiteListError::Malformed);
                }
                Some(b'\\') => return Err(SiteListError::Malformed),
                Some(c) if !(0x20..=0x7e).contains(&c) => return Err(SiteListError::Malformed),
                Some(_) => self.i += 1,
            }
        }
    }

    fn number(&mut self) -> Result<u32, SiteListError> {
        let start = self.i;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        let digits = self.b.get(start..self.i).ok_or(SiteListError::Malformed)?;
        if digits.is_empty() || digits.len() > 10 {
            return Err(SiteListError::Malformed);
        }
        std::str::from_utf8(digits)
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or(SiteListError::Malformed)
    }

    fn domains(&mut self) -> Result<Vec<String>, SiteListError> {
        self.eat(b'[')?;
        let mut out = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(out);
        }
        loop {
            self.skip_ws();
            let raw = self.string()?;
            if out.len() >= MAX_DOMAINS {
                return Err(SiteListError::TooManyDomains);
            }
            out.push(validate_domain(raw)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(out);
                }
                _ => return Err(SiteListError::Malformed),
            }
        }
    }
}

fn parse_list(json: &str) -> Result<(u32, Vec<String>), SiteListError> {
    if json.len() > MAX_LIST_BYTES {
        return Err(SiteListError::TooLarge);
    }
    let mut p = Json {
        b: json.as_bytes(),
        i: 0,
    };
    let mut version: Option<u32> = None;
    let mut domains: Option<Vec<String>> = None;
    p.skip_ws();
    p.eat(b'{')?;
    loop {
        p.skip_ws();
        let key = p.string()?;
        p.skip_ws();
        p.eat(b':')?;
        p.skip_ws();
        match key {
            "version" if version.is_none() => version = Some(p.number()?),
            "domains" if domains.is_none() => domains = Some(p.domains()?),
            _ => return Err(SiteListError::Malformed),
        }
        p.skip_ws();
        match p.peek() {
            Some(b',') => p.i += 1,
            Some(b'}') => {
                p.i += 1;
                break;
            }
            _ => return Err(SiteListError::Malformed),
        }
    }
    p.skip_ws();
    if p.i != p.b.len() {
        return Err(SiteListError::Malformed);
    }
    match (version, domains) {
        (Some(v), Some(d)) if v >= 1 => Ok((v, d)),
        _ => Err(SiteListError::Malformed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_builtin_list_matches_subdomains_but_not_look_alikes() -> Result<(), SiteListError> {
        let sites = TwoFactorSites::builtin();
        assert_eq!(sites.version(), BUILTIN_VERSION);
        assert!(sites.offers_2fa("https://github.com/login"));
        assert!(sites.offers_2fa("https://gist.github.com"));
        assert!(!sites.offers_2fa("https://notgithub.com"));
        assert!(!sites.offers_2fa("https://example.org"));
        Ok(())
    }

    #[test]
    fn a_newer_complete_list_in_json_replaces_the_builtin_list() -> Result<(), SiteListError> {
        let next = TwoFactorSites::builtin()
            .upgrade_from_json(r#"{"version": 2, "domains": ["Example.org", "example.net"]}"#)?;
        assert_eq!(next.version(), 2);
        assert!(next.offers_2fa("https://example.org"));
        assert!(next.offers_2fa("https://login.example.net"));
        assert!(!next.offers_2fa("https://github.com"));
        Ok(())
    }

    #[test]
    fn a_list_that_is_not_newer_is_refused() -> Result<(), SiteListError> {
        let builtin = TwoFactorSites::builtin();
        let same = builtin.upgrade_from_json(r#"{"version": 1, "domains": ["a.com"]}"#);
        assert_eq!(same, Err(SiteListError::NotNewer));
        let older = builtin.upgrade_from_json(r#"{"version": 0, "domains": ["a.com"]}"#);
        assert_eq!(older, Err(SiteListError::Malformed));
        Ok(())
    }

    #[test]
    fn an_oversized_list_is_refused_before_parsing() -> Result<(), SiteListError> {
        let padding = "a".repeat(MAX_LIST_BYTES);
        let json = format!(r#"{{"version": 2, "domains": ["{padding}.com"]}}"#);
        assert_eq!(
            TwoFactorSites::from_json(&json),
            Err(SiteListError::TooLarge)
        );
        Ok(())
    }

    #[test]
    fn too_many_domains_are_refused() -> Result<(), SiteListError> {
        let items: Vec<String> = (0..=MAX_DOMAINS)
            .map(|i| format!("\"d{i}.example\""))
            .collect();
        let json = format!(r#"{{"version": 2, "domains": [{}]}}"#, items.join(","));
        assert_eq!(
            TwoFactorSites::from_json(&json),
            Err(SiteListError::TooManyDomains)
        );
        Ok(())
    }

    #[test]
    fn invalid_domains_are_refused() -> Result<(), SiteListError> {
        for bad in [
            "bad domain.com",
            "a..b.com",
            "-a.com",
            "nodot",
            "a/b.com",
            "",
        ] {
            let json = format!(r#"{{"version": 2, "domains": ["{bad}"]}}"#);
            assert_eq!(
                TwoFactorSites::from_json(&json),
                Err(SiteListError::InvalidDomain),
                "{bad}"
            );
        }
        Ok(())
    }

    #[test]
    fn shapes_outside_the_list_format_are_refused() -> Result<(), SiteListError> {
        for json in [
            r#"{"version": 2, "domains": ["a.com"], "extra": 1}"#,
            r#"{"version": 2, "version": 3, "domains": ["a.com"]}"#,
            r#"{"version": 2}"#,
            r#"{"version": -2, "domains": ["a.com"]}"#,
            r#"{"version": 2, "domains": ["a\u0041.com"]}"#,
            r#"{"version": 2, "domains": ["a.com"],}"#,
            r#"{"version": 2, "domains": ["a.com"]} trailing"#,
            r#"{"version": 2, "domains": ["a.com" "b.com"]}"#,
            "",
        ] {
            assert_eq!(
                TwoFactorSites::from_json(json),
                Err(SiteListError::Malformed),
                "{json}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_list_with_no_domains_is_refused() -> Result<(), SiteListError> {
        assert_eq!(
            TwoFactorSites::from_json(r#"{"version": 2, "domains": []}"#),
            Err(SiteListError::Empty)
        );
        Ok(())
    }

    #[test]
    fn host_normalization_drops_scheme_userinfo_port_and_path() -> Result<(), SiteListError> {
        assert_eq!(
            host_of("https://user:pw@GitHub.com:443/a?b#c"),
            "github.com"
        );
        assert_eq!(site_key("https://www.example.org/"), "example.org");
        assert_eq!(
            site_label("https://gist.github.com"),
            Some("github".to_string())
        );
        Ok(())
    }
}
