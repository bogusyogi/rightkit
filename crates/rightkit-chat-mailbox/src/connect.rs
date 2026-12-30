//! The WebSocket to the mailbox: through `HTTPS_PROXY` when the environment has one, and with the certificates the
//! system trusts, which is what a Claude cloud machine needs.

use std::sync::Arc;

use rustls::pki_types::ServerName;
use rustls_platform_verifier::BuilderVerifierExt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::WebSocketStream;
use url::Url;

use crate::protocol::MAX_FRAME_BYTES;

/// Which HTTP proxy the connection goes through.
#[derive(Clone, Default)]
pub enum Proxy {
    /// `HTTPS_PROXY` (or `ALL_PROXY`), `HTTP_PROXY` for a plain address, and `NO_PROXY`, either case.
    #[default]
    Environment,
    None,
    /// An `http://` proxy, which may carry a user and password.
    Url(String),
}

impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The address may carry a password.
        f.write_str(match self {
            Proxy::Environment => "Environment",
            Proxy::None => "None",
            Proxy::Url(_) => "Url(<redacted>)",
        })
    }
}

pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

pub(crate) type Socket = WebSocketStream<Box<dyn Stream>>;

#[derive(Debug, PartialEq, Eq)]
struct Via {
    host: String,
    port: u16,
    user: Option<(String, String)>,
}

fn skipped(no_proxy: &str, host: &str) -> bool {
    no_proxy.split(',').map(str::trim).any(|entry| {
        let entry = entry.trim_start_matches("*.").trim_start_matches('.');
        entry == "*"
            || (!entry.is_empty()
                && (host.eq_ignore_ascii_case(entry)
                    || host
                        .to_ascii_lowercase()
                        .ends_with(&format!(".{}", entry.to_ascii_lowercase()))))
    })
}

fn via(
    proxy: &Proxy,
    target: &Url,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Option<Via>, String> {
    let either = |name: &str| {
        env(name)
            .or_else(|| env(&name.to_ascii_lowercase()))
            .filter(|v| !v.is_empty())
    };
    let address = match proxy {
        Proxy::None => return Ok(None),
        Proxy::Url(address) => address.clone(),
        Proxy::Environment => {
            let host = target.host_str().unwrap_or_default();
            if either("NO_PROXY").is_some_and(|list| skipped(&list, host)) {
                return Ok(None);
            }
            let own = if target.scheme() == "wss" {
                "HTTPS_PROXY"
            } else {
                "HTTP_PROXY"
            };
            match either(own).or_else(|| either("ALL_PROXY")) {
                Some(address) => address,
                None => return Ok(None),
            }
        }
    };
    let address = if address.contains("://") {
        address
    } else {
        format!("http://{address}")
    };
    let url = Url::parse(&address).map_err(|_| "the proxy address is not valid".to_string())?;
    if url.scheme() != "http" {
        return Err("only an http:// proxy is supported".into());
    }
    let host = url.host_str().ok_or("the proxy has no host")?.to_string();
    let user = (!url.username().is_empty()).then(|| {
        (
            decoded(url.username()),
            decoded(url.password().unwrap_or_default()),
        )
    });
    Ok(Some(Via {
        host,
        port: url.port_or_known_default().unwrap_or(80),
        user,
    }))
}

/// `ws`, `wss`, `http` or `https`, to the mailbox's `/mailbox` route.
pub(crate) fn mailbox_url(address: &str) -> Result<Url, String> {
    let mut url =
        Url::parse(address).map_err(|_| "the mailbox address is not valid".to_string())?;
    let scheme = match url.scheme() {
        "ws" | "http" => "ws",
        "wss" | "https" => "wss",
        _ => return Err("the mailbox address must be http or https".into()),
    };
    url.set_scheme(scheme)
        .map_err(|()| "the mailbox address is not valid".to_string())?;
    let loopback = match url.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    if scheme == "ws" && !loopback {
        return Err("only this computer may be reached without TLS".into());
    }
    if url.path() == "/" {
        url.set_path("/mailbox");
    }
    Ok(url)
}

/// The host as the mailbox sees it, which the sign-in signature names.
pub(crate) fn host_of(url: &Url) -> String {
    match (url.host_str().unwrap_or_default(), url.port()) {
        (host, Some(port)) => format!("{host}:{port}"),
        (host, None) => host.to_string(),
    }
}

async fn tunnel(via: &Via, host: &str, port: u16) -> Result<TcpStream, String> {
    let mut stream = TcpStream::connect((via.host.as_str(), via.port))
        .await
        .map_err(|e| format!("the proxy does not answer: {e}"))?;
    let mut request = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n");
    if let Some((user, password)) = &via.user {
        request.push_str(&format!(
            "Proxy-Authorization: Basic {}\r\n",
            base64(format!("{user}:{password}").as_bytes())
        ));
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|e| format!("the proxy: {e}"))?;
    // One byte at a time, so nothing after the answer is taken from the tunnel.
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n\r\n") {
        if answer.len() > 8 * 1024 {
            return Err("the proxy's answer is too long".into());
        }
        answer.push(
            stream
                .read_u8()
                .await
                .map_err(|e| format!("the proxy closed the connection: {e}"))?,
        );
    }
    let status = String::from_utf8_lossy(&answer);
    let status = status.lines().next().unwrap_or_default();
    if status.split_whitespace().nth(1) != Some("200") {
        return Err(format!("the proxy refused: {status}"));
    }
    Ok(stream)
}

/// A user or password as written in a URL, with its `%xx` read.
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let pair = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match pair {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let mut value = 0u32;
        for i in 0..3 {
            value = (value << 8) | u32::from(chunk.get(i).copied().unwrap_or(0));
        }
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((value >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Opens the WebSocket.
pub(crate) async fn connect(url: &Url, proxy: &Proxy) -> Result<Socket, String> {
    let host = url.host_str().ok_or("the mailbox has no host")?.to_string();
    let port = url.port_or_known_default().unwrap_or(443);
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let tcp = match via(proxy, url, |name| std::env::var(name).ok())? {
        Some(via) => tunnel(&via, &host, port).await?,
        None => TcpStream::connect((bare, port))
            .await
            .map_err(|e| format!("the mailbox does not answer: {e}"))?,
    };
    let stream: Box<dyn Stream> = if url.scheme() == "wss" {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .and_then(|builder| builder.with_platform_verifier())
            .map_err(|e| format!("the system's certificates cannot be used: {e}"))?
            .with_no_client_auth();
        let name = ServerName::try_from(bare.to_string())
            .map_err(|_| "the mailbox host is not valid".to_string())?;
        let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(name, tcp)
            .await
            .map_err(|e| format!("TLS: {e}"))?;
        Box::new(tls)
    } else {
        Box::new(tcp)
    };
    let request = url
        .as_str()
        .into_client_request()
        .map_err(|e| e.to_string())?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME_BYTES))
        .max_frame_size(Some(MAX_FRAME_BYTES));
    let (socket, _) = tokio_tungstenite::client_async_with_config(request, stream, Some(config))
        .await
        .map_err(|e| format!("the mailbox refused: {e}"))?;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn https_proxy_is_used_and_no_proxy_is_kept_to() {
        let url = mailbox_url("https://mail.example.com").unwrap();
        let found = via(
            &Proxy::Environment,
            &url,
            env(&[("https_proxy", "http://me:pw@proxy.local:3128")]),
        )
        .unwrap()
        .unwrap();
        assert_eq!((found.host.as_str(), found.port), ("proxy.local", 3128));
        assert_eq!(found.user, Some(("me".into(), "pw".into())));
        for skip in ["mail.example.com", ".example.com", "*.example.com", "*"] {
            let vars = |name: &str| match name {
                "NO_PROXY" => Some(format!("localhost, {skip}")),
                "HTTPS_PROXY" => Some("proxy.local:1".into()),
                _ => None,
            };
            assert_eq!(
                via(&Proxy::Environment, &url, vars).unwrap(),
                None,
                "{skip}"
            );
        }
        // Only HTTPS_PROXY applies to a TLS address.
        let http_only = env(&[("HTTP_PROXY", "http://proxy.local:3128")]);
        assert_eq!(via(&Proxy::Environment, &url, http_only).unwrap(), None);
    }

    #[test]
    fn a_proxy_that_is_not_http_is_refused() {
        let url = mailbox_url("https://mail.example.com").unwrap();
        assert!(via(&Proxy::Url("socks5://p:1".into()), &url, env(&[])).is_err());
    }

    #[test]
    fn l5_a_proxys_user_and_password_are_decoded() {
        let url = mailbox_url("https://mail.example.com").unwrap();
        let proxy = Proxy::Url("http://me%40corp:p%40ss%3Aw@proxy.local:3128".into());
        let found = via(&proxy, &url, env(&[])).unwrap().unwrap();
        assert_eq!(found.user, Some(("me@corp".into(), "p@ss:w".into())));
    }

    #[test]
    fn basic_credentials_are_base64() {
        assert_eq!(
            base64(b"Aladdin:open sesame"),
            "QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
    }
}
