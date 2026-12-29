#[allow(unused_imports)]
use super::*;


/// A loopback SOCKS5 proxy (RFC 1928, CONNECT only, no auth) that is the single
/// resolver for one browser session. Each connection's name is resolved once,
/// checked by the same navigation guard and trust policy the interceptor uses,
/// and connected to exactly the validated addresses. This closes DNS rebinding:
/// the interceptor's own lookup only decides whether a request may start.
///
/// Exposure: the listener binds 127.0.0.1 only (never 0.0.0.0 or ::), lives
/// exactly as long as its `BrowserSession`, and is unauthenticated because
/// Chrome cannot send SOCKS5 credentials from launch flags. Any local process
/// that finds the port while the session lives can use it, but it gets nothing
/// the guard would not allow the session itself: every target is still resolved
/// and checked here. When an upstream HTTP proxy is configured, such a process
/// could reach guard-approved destinations through that proxy's credentials.
///
/// Limits: the SOCKS greeting and request must finish within
/// `EGRESS_HANDSHAKE_TIMEOUT`, resolving and connecting within
/// `EGRESS_CONNECT_TIMEOUT`, a relay closes after `EGRESS_IDLE_TIMEOUT` without
/// bytes in either direction, and at most `EGRESS_MAX_RELAYS` relays run at once
/// (further clients are closed at accept).
pub(crate) struct EgressProxy {
    pub(crate) port: u16,
    pub(crate) task: tokio::task::JoinHandle<()>,
}

impl Drop for EgressProxy {
    fn drop(&mut self) {
        // Aborting the accept loop drops its JoinSet, which aborts every relay.
        self.task.abort();
    }
}

impl EgressProxy {
    pub(crate) async fn start(
        navigation_trust: Arc<std::sync::Mutex<BrowserNavigationTrustV1>>,
        host_policy: Arc<std::sync::Mutex<HashMap<String, BrowserNetworkDecisionV1>>>,
    ) -> Result<Self, String> {
        // `--proxy-server` makes Chrome ignore HTTP(S)_PROXY/ALL_PROXY/PAC, so the
        // relay itself must honour them. A set but unusable value fails closed.
        let upstream = Arc::new(UpstreamProxyConfig::from_env()?);
        // Loopback only: the proxy must never be reachable from another host.
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|e| format!("could not start the browser egress proxy: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("could not start the browser egress proxy: {e}"))?
            .port();
        let task = tokio::spawn(async move {
            let mut relays = tokio::task::JoinSet::new();
            loop {
                let accepted = listener.accept().await;
                while relays.try_join_next().is_some() {}
                let Ok((client, _)) = accepted else {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    continue;
                };
                if relays.len() >= EGRESS_MAX_RELAYS {
                    tracing::warn!(
                        limit = EGRESS_MAX_RELAYS,
                        "browser egress proxy at its relay limit; closing new connection"
                    );
                    drop(client);
                    continue;
                }
                let trust = Arc::clone(&navigation_trust);
                let policy = Arc::clone(&host_policy);
                let upstream = Arc::clone(&upstream);
                relays.spawn(async move {
                    if let Err(error) = socks5_relay(client, trust, policy, upstream).await {
                        tracing::debug!(%error, "browser egress relay ended with an error");
                    }
                });
            }
        });
        Ok(Self { port, task })
    }
}

/// Reads the SOCKS5 greeting and CONNECT request. `Ok(None)` means the client
/// was already answered with a refusal.
pub(crate) async fn socks5_read_request(
    client: &mut tokio::net::TcpStream,
) -> std::io::Result<Option<(String, u16)>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    const UNSUPPORTED: [u8; 10] = [5, 7, 0, 1, 0, 0, 0, 0, 0, 0]; // command not supported

    let mut greeting = [0u8; 2];
    client.read_exact(&mut greeting).await?;
    let mut methods = vec![0u8; usize::from(greeting[1])];
    client.read_exact(&mut methods).await?;
    if greeting[0] != 5 || !methods.contains(&0) {
        client.write_all(&[5, 0xff]).await?;
        return Ok(None);
    }
    client.write_all(&[5, 0]).await?;

    let mut request = [0u8; 4];
    client.read_exact(&mut request).await?;
    // Hosts are spelled as `url::Url::host_str` spells them, so host-policy
    // keys and trusted domains match the interceptor's view of the same request.
    let host = match request[3] {
        1 => {
            let mut ip = [0u8; 4];
            client.read_exact(&mut ip).await?;
            std::net::Ipv4Addr::from(ip).to_string()
        }
        3 => {
            let mut len = [0u8; 1];
            client.read_exact(&mut len).await?;
            let mut name = vec![0u8; usize::from(len[0])];
            client.read_exact(&mut name).await?;
            String::from_utf8_lossy(&name).to_ascii_lowercase()
        }
        4 => {
            let mut ip = [0u8; 16];
            client.read_exact(&mut ip).await?;
            format!("[{}]", std::net::Ipv6Addr::from(ip))
        }
        _ => {
            client.write_all(&UNSUPPORTED).await?;
            return Ok(None);
        }
    };
    let port = client.read_u16().await?;
    if request[0] != 5 || request[1] != 1 {
        client.write_all(&UNSUPPORTED).await?;
        return Ok(None);
    }
    Ok(Some((host, port)))
}

pub(crate) async fn socks5_relay(
    mut client: tokio::net::TcpStream,
    navigation_trust: Arc<std::sync::Mutex<BrowserNavigationTrustV1>>,
    host_policy: Arc<std::sync::Mutex<HashMap<String, BrowserNetworkDecisionV1>>>,
    upstream_proxy: Arc<UpstreamProxyConfig>,
) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    const REFUSED: [u8; 10] = [5, 2, 0, 1, 0, 0, 0, 0, 0, 0]; // not allowed by ruleset
    const UNREACHABLE: [u8; 10] = [5, 5, 0, 1, 0, 0, 0, 0, 0, 0]; // connection refused
    const TIMED_OUT: [u8; 10] = [5, 4, 0, 1, 0, 0, 0, 0, 0, 0]; // host unreachable

    let request = tokio::time::timeout(EGRESS_HANDSHAKE_TIMEOUT, socks5_read_request(&mut client))
        .await
        .map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::TimedOut, "SOCKS5 handshake timed out")
        })??;
    let Some((host, port)) = request else {
        return Ok(());
    };

    let trust = navigation_trust
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let Ok(policy) = trust.policy() else {
        return client.write_all(&REFUSED).await;
    };
    let host_allowlisted = host_policy
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&host)
        .copied()
        == Some(BrowserNetworkDecisionV1::Allow);
    // The guard always resolves and checks the name here, with or without an
    // upstream proxy; only the checked addresses are ever dialled or named.
    let addrs = match tokio::time::timeout(
        EGRESS_CONNECT_TIMEOUT,
        resolve_browser_target_with_trust_and_allowlist(&host, port, &policy, host_allowlisted),
    )
    .await
    {
        Ok(Ok(addrs)) if !addrs.is_empty() => addrs,
        Ok(_) => return client.write_all(&REFUSED).await,
        Err(_) => return client.write_all(&TIMED_OUT).await,
    };
    let route = upstream_proxy.route(&host, port);
    let connected = tokio::time::timeout(EGRESS_CONNECT_TIMEOUT, async {
        match route {
            None => tokio::net::TcpStream::connect(&addrs[..]).await,
            Some(proxy) => proxy.connect_tunnel(&addrs).await,
        }
    })
    .await;
    let upstream = match connected {
        Ok(Ok(upstream)) => upstream,
        Ok(Err(_)) => return client.write_all(&UNREACHABLE).await,
        Err(_) => return client.write_all(&TIMED_OUT).await,
    };
    client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    relay_with_idle_timeout(client, upstream, EGRESS_IDLE_TIMEOUT).await
}

/// Copies bytes both ways until both sides close, an error occurs, or `idle`
/// passes with no bytes moving in either direction (reads or writes).
pub(crate) async fn relay_with_idle_timeout(
    a: tokio::net::TcpStream,
    b: tokio::net::TcpStream,
    idle: std::time::Duration,
) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let timed_out =
        || std::io::Error::new(std::io::ErrorKind::TimedOut, "browser egress relay idle");
    let (mut a_read, mut a_write) = a.into_split();
    let (mut b_read, mut b_write) = b.into_split();
    let mut a_buf = vec![0u8; 16 * 1024];
    let mut b_buf = vec![0u8; 16 * 1024];
    let (mut a_open, mut b_open) = (true, true);
    while a_open || b_open {
        // A fresh sleep per iteration: any completed read restarts the clock.
        tokio::select! {
            read = a_read.read(&mut a_buf), if a_open => {
                let n = read?;
                if n == 0 {
                    a_open = false;
                    if let Err(error) = b_write.shutdown().await {
                        tracing::debug!(%error, "browser egress relay: closing the write side failed");
                    }
                } else {
                    tokio::time::timeout(idle, b_write.write_all(&a_buf[..n]))
                        .await
                        .map_err(|_| timed_out())??;
                }
            }
            read = b_read.read(&mut b_buf), if b_open => {
                let n = read?;
                if n == 0 {
                    b_open = false;
                    if let Err(error) = a_write.shutdown().await {
                        tracing::debug!(%error, "browser egress relay: closing the write side failed");
                    }
                } else {
                    tokio::time::timeout(idle, a_write.write_all(&b_buf[..n]))
                        .await
                        .map_err(|_| timed_out())??;
                }
            }
            () = tokio::time::sleep(idle) => return Err(timed_out()),
        }
    }
    Ok(())
}

/// An HTTP proxy the relay tunnels through with `CONNECT`. The proxy itself is
/// operator configuration and is dialled without the navigation guard (it is
/// usually loopback or private); the guard governs only the destinations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UpstreamProxy {
    pub(crate) host: String,
    pub(crate) port: u16,
    /// `Proxy-Authorization` value from the URL's userinfo; never logged.
    pub(crate) authorization: Option<String>,
}

impl UpstreamProxy {
    /// Parses one proxy variable. A bare `host:port` means `http://host:port`.
    /// Only `http://` is supported; anything else fails closed. Errors name the
    /// variable, never its value, which may carry credentials.
    pub(crate) fn parse(variable: &str, value: &str) -> Result<Self, String> {
        let value = value.trim();
        let with_scheme = if value.contains("://") {
            value.to_string()
        } else {
            format!("http://{value}")
        };
        let invalid = || {
            format!(
                "{variable} is set but is not a usable proxy URL; the browser will not start \
                 rather than bypass the configured proxy"
            )
        };
        let url = url::Url::parse(&with_scheme).map_err(|_| invalid())?;
        if url.scheme() != "http" {
            return Err(format!(
                "{variable} uses the `{}` scheme; the browser egress proxy can only tunnel \
                 through an http:// proxy, so the browser will not start rather than bypass it",
                url.scheme()
            ));
        }
        let host = match url.host().ok_or_else(invalid)? {
            url::Host::Domain(domain) if !domain.is_empty() => domain.to_string(),
            url::Host::Domain(_) => return Err(invalid()),
            url::Host::Ipv4(ip) => ip.to_string(),
            url::Host::Ipv6(ip) => ip.to_string(),
        };
        let port = url.port_or_known_default().ok_or_else(invalid)?;
        let authorization = if url.username().is_empty() && url.password().is_none() {
            None
        } else {
            let user = percent_decode(url.username()).ok_or_else(invalid)?;
            let password = percent_decode(url.password().unwrap_or("")).ok_or_else(invalid)?;
            let mut credentials = user;
            credentials.push(b':');
            credentials.extend_from_slice(&password);
            Some(format!(
                "Basic {}",
                rightkit_crypto::base64_encode(&credentials)
            ))
        };
        Ok(Self {
            host,
            port,
            authorization,
        })
    }

    /// Opens a `CONNECT` tunnel to the first checked address the proxy accepts.
    /// The request names the checked IP literal, never the hostname, so the
    /// proxy cannot resolve the name to a different address. Chrome runs TLS end
    /// to end through the tunnel.
    pub(crate) async fn connect_tunnel(
        &self,
        targets: &[std::net::SocketAddr],
    ) -> std::io::Result<tokio::net::TcpStream> {
        let mut last_error = std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no checked address to connect to",
        );
        for target in targets {
            match self.connect_one(*target).await {
                Ok(stream) => return Ok(stream),
                Err(error) => last_error = error,
            }
        }
        Err(last_error)
    }

    pub(crate) async fn connect_one(
        &self,
        target: std::net::SocketAddr,
    ) -> std::io::Result<tokio::net::TcpStream> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect((self.host.as_str(), self.port)).await?;
        let authority = connect_authority(target);
        let mut request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
        if let Some(authorization) = &self.authorization {
            request.push_str("Proxy-Authorization: ");
            request.push_str(authorization);
            request.push_str("\r\n");
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).await?;

        // Read the response head one byte at a time so no tunnel bytes that
        // follow it are consumed here.
        let mut head = Vec::with_capacity(256);
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() >= EGRESS_MAX_PROXY_RESPONSE {
                return Err(std::io::Error::other(
                    "upstream proxy response head too large",
                ));
            }
            if stream.read(&mut byte).await? == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "upstream proxy closed during CONNECT",
                ));
            }
            head.push(byte[0]);
        }
        let status_line = head.split(|b| *b == b'\n').next().unwrap_or_default();
        let status = String::from_utf8_lossy(status_line);
        let mut parts = status.split_whitespace();
        let version_ok = parts.next().is_some_and(|v| v.starts_with("HTTP/1."));
        let code = parts.next().unwrap_or_default();
        if version_ok && code.len() == 3 && code.starts_with('2') {
            Ok(stream)
        } else {
            Err(std::io::Error::other(format!(
                "upstream proxy refused CONNECT: {}",
                status.trim()
            )))
        }
    }
}

/// One `NO_PROXY` entry, matched against the hostname Chrome asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NoProxyEntry {
    /// `*`: no destination uses the upstream proxy.
    All,
    /// `example.com`, `.example.com` or `*.example.com`: the name and its subdomains.
    Domain(String),
    /// An IP literal, matched only against an IP-literal destination.
    Ip(std::net::IpAddr),
    /// `10.0.0.0/8` style, matched only against an IP-literal destination.
    Cidr(std::net::IpAddr, u8),
}

impl NoProxyEntry {
    /// Parses one entry. Unparseable entries are dropped, which sends more
    /// traffic through the proxy, never less.
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let entry = raw.trim().to_ascii_lowercase();
        if entry.is_empty() {
            return None;
        }
        if entry == "*" {
            return Some(Self::All);
        }
        if let Some((addr, len)) = entry.split_once('/') {
            let ip = addr
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<std::net::IpAddr>()
                .ok()?;
            let len = len.parse::<u8>().ok()?;
            let max = if ip.is_ipv4() { 32 } else { 128 };
            return (len <= max).then_some(Self::Cidr(ip, len));
        }
        let unbracketed = entry.trim_start_matches('[').trim_end_matches(']');
        if let Ok(ip) = unbracketed.parse::<std::net::IpAddr>() {
            return Some(Self::Ip(ip));
        }
        // `[v6]:port` or `name:port`: the port is ignored, as curl does.
        if let Some((bracketed, _)) = entry.strip_prefix('[').and_then(|e| e.split_once("]:")) {
            return bracketed.parse().ok().map(Self::Ip);
        }
        let name = match entry.rsplit_once(':') {
            Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
            _ => entry.as_str(),
        };
        if let Ok(ip) = name.parse::<std::net::IpAddr>() {
            return Some(Self::Ip(ip));
        }
        let domain = name.trim_start_matches('*').trim_start_matches('.');
        (!domain.is_empty()).then(|| Self::Domain(domain.to_string()))
    }

    /// `host` is spelled as the SOCKS request gives it (lowercase name, or an
    /// IP literal with IPv6 in brackets).
    pub(crate) fn matches(&self, host: &str) -> bool {
        let ip = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .ok();
        match (self, ip) {
            (Self::All, _) => true,
            (Self::Ip(entry), Some(ip)) => *entry == ip,
            (Self::Cidr(net, len), Some(ip)) => ip_in_cidr(ip, *net, *len),
            (Self::Domain(domain), None) => {
                let host = host.trim_end_matches('.');
                host == domain
                    || host
                        .strip_suffix(domain.as_str())
                        .is_some_and(|prefix| prefix.ends_with('.'))
            }
            _ => false,
        }
    }
}

/// The upstream proxies Chrome would have used without `--proxy-server`, read
/// from the standard variables (lowercase wins over uppercase, as curl does).
/// Port 80 uses `http_proxy`, every other port `https_proxy`; each falls back to
/// `all_proxy`. `no_proxy` destinations connect directly, exactly as with no
/// upstream configured.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UpstreamProxyConfig {
    pub(crate) http: Option<UpstreamProxy>,
    pub(crate) https: Option<UpstreamProxy>,
    pub(crate) all: Option<UpstreamProxy>,
    pub(crate) no_proxy: Vec<NoProxyEntry>,
}

impl UpstreamProxyConfig {
    pub(crate) fn from_env() -> Result<Self, String> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    pub(crate) fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let first_set = |names: [&'static str; 2]| {
            names.into_iter().find_map(|name| {
                lookup(name)
                    .filter(|value| !value.trim().is_empty())
                    .map(|value| (name, value))
            })
        };
        let proxy = |names: [&'static str; 2]| {
            first_set(names)
                .map(|(name, value)| UpstreamProxy::parse(name, &value))
                .transpose()
        };
        Ok(Self {
            http: proxy(["http_proxy", "HTTP_PROXY"])?,
            https: proxy(["https_proxy", "HTTPS_PROXY"])?,
            all: proxy(["all_proxy", "ALL_PROXY"])?,
            no_proxy: first_set(["no_proxy", "NO_PROXY"])
                .map(|(_, value)| {
                    value
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .filter_map(NoProxyEntry::parse)
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    /// The proxy for a checked destination, or `None` to connect directly.
    pub(crate) fn route(&self, host: &str, port: u16) -> Option<&UpstreamProxy> {
        if self.no_proxy.iter().any(|entry| entry.matches(host)) {
            return None;
        }
        let scheme_proxy = if port == 80 { &self.http } else { &self.https };
        scheme_proxy.as_ref().or(self.all.as_ref())
    }
}
