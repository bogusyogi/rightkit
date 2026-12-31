//! A loopback egress proxy that lives for one remote yt-dlp run. The tool looks no name up
//! and sends every request, each redirect hop included, through `--proxy`, so every
//! destination is resolved once, held to the public-web policy and connected by the address
//! that was vetted.

use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, MutexGuard,
    },
    thread,
    time::{Duration, Instant},
};

use rightkit_http::urlguard::strict_public_web_policy;
use rightkit_http::{parse_url_target, AddressPolicy, HttpError};

/// Largest request or response head; cookie headers can be long.
const MAX_HEAD: usize = 64 * 1024;
/// Connections served at once; further ones are closed.
const MAX_CONNECTIONS: usize = 64;
const HEAD_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// A connection with no byte in either direction for this long is closed.
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const IDLE_CHECK: Duration = Duration::from_secs(1);

const BAD_REQUEST: &str = "400 Bad Request";
const REFUSED: &str = "403 refusing to fetch this address";
const UNREACHABLE: &str = "502 Bad Gateway";

type Dial = Arc<dyn Fn(SocketAddr) -> io::Result<TcpStream> + Send + Sync>;

/// Only `http://` and `https://` URLs are handed to the fetch tool.
pub(crate) fn require_web_url(url: &str) -> Result<(), String> {
    if ["http://", "https://"].iter().any(|scheme| {
        url.get(..scheme.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(scheme))
    }) {
        Ok(())
    } else {
        Err("refusing to fetch a URL that is not http or https".to_string())
    }
}

struct Shared {
    policy: AddressPolicy,
    dial: Dial,
    stopped: AtomicBool,
    open: Mutex<Open>,
}

/// The sockets of the connections being served, so a stop can end them.
#[derive(Default)]
struct Open {
    next: u64,
    /// The one handle of each socket, shared: Windows now and then answers "not connected" to a shutdown of a
    /// duplicate of a socket opened by `connect_timeout`, and the connection stays open.
    sockets: HashMap<u64, Vec<Arc<TcpStream>>>,
}

impl Shared {
    fn open(&self) -> MutexGuard<'_, Open> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The running proxy: each request that goes through it, every redirect hop included, reaches only public web addresses,
/// looked up once here. Dropping it closes the listener and every connection.
pub struct EgressProxy {
    addr: SocketAddr,
    shared: Arc<Shared>,
    accept: Option<thread::JoinHandle<()>>,
}

impl EgressProxy {
    /// Starts it on a free loopback port.
    pub fn start() -> io::Result<Self> {
        Self::start_with(
            strict_public_web_policy(),
            Arc::new(|addr| TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)),
        )
    }

    fn start_with(policy: AddressPolicy, dial: Dial) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(Shared {
            policy,
            dial,
            stopped: AtomicBool::new(false),
            open: Mutex::default(),
        });
        let serving = shared.clone();
        let accept = thread::Builder::new()
            .name("rightkit-fetch-egress".into())
            .spawn(move || accept_loop(&listener, &serving))?;
        Ok(Self {
            addr,
            shared,
            accept: Some(accept),
        })
    }

    /// Its address, `http://127.0.0.1:PORT`: the value for yt-dlp's `--proxy`.
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for EgressProxy {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        for socket in self.shared.open().sockets.values().flatten() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        // Wakes the blocking accept; without it the thread cannot be joined.
        if TcpStream::connect_timeout(&self.addr, Duration::from_secs(1)).is_ok() {
            if let Some(accept) = self.accept.take() {
                let _ = accept.join();
            }
        }
    }
}

fn accept_loop(listener: &TcpListener, shared: &Arc<Shared>) {
    for client in listener.incoming() {
        if shared.stopped.load(Ordering::SeqCst) {
            break;
        }
        let Ok(client) = client else {
            thread::sleep(Duration::from_millis(50));
            continue;
        };
        let Some(slot) = Slot::claim(shared) else {
            continue;
        };
        thread::spawn(move || {
            // A failed connection is the tool's to report: it sees the answer or the close.
            let _ = serve(&slot, client);
        });
    }
}

/// One served connection's place among [`MAX_CONNECTIONS`].
struct Slot {
    shared: Arc<Shared>,
    id: u64,
}

impl Slot {
    fn claim(shared: &Arc<Shared>) -> Option<Self> {
        let mut open = shared.open();
        if open.sockets.len() >= MAX_CONNECTIONS {
            return None;
        }
        open.next += 1;
        let id = open.next;
        open.sockets.insert(id, Vec::new());
        Some(Self {
            shared: shared.clone(),
            id,
        })
    }

    /// Ties `socket` to this connection; refused once the proxy is stopping.
    fn hold(&self, socket: &Arc<TcpStream>) -> io::Result<()> {
        let mut open = self.shared.open();
        if self.shared.stopped.load(Ordering::SeqCst) {
            return Err(io::Error::other("the proxy is stopping"));
        }
        open.sockets
            .entry(self.id)
            .or_default()
            .push(socket.clone());
        Ok(())
    }

    /// Looks `host` up once, vets every address and connects to one of those.
    fn reach(&self, host: &str, port: u16) -> Result<Arc<TcpStream>, &'static str> {
        let addrs = match self.shared.policy.resolve_vetted(host, port) {
            Ok(addrs) => addrs,
            Err(HttpError::AddressDenied { .. }) => return Err(REFUSED),
            Err(_) => return Err(UNREACHABLE),
        };
        for addr in addrs {
            if let Ok(upstream) = (self.shared.dial)(addr) {
                let upstream = Arc::new(upstream);
                self.hold(&upstream).map_err(|_| UNREACHABLE)?;
                return Ok(upstream);
            }
        }
        Err(UNREACHABLE)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.shared.open().sockets.remove(&self.id);
    }
}

/// The host and port of an authority written as an ASCII name, dotted quad or bracketed IPv6,
/// with no user info. `default_port` is `None` when the port must be written.
fn endpoint(authority: &str, default_port: Option<u16>) -> Option<(String, u16)> {
    if !authority
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b))
    {
        return None;
    }
    let written = authority
        .rsplit_once(':')
        .is_some_and(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    let target = parse_url_target(&format!("http://{authority}")).ok()?;
    let port = if written {
        target.port()
    } else {
        default_port?
    };
    (port != 0).then(|| (target.host().to_string(), port))
}

/// A message head up to and including its blank line, and the bytes read past it.
fn read_head(mut from: &TcpStream) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let mut head = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(end) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = head.split_off(end + 4);
            return Ok((head, rest));
        }
        if head.len() > MAX_HEAD {
            return Err(io::Error::other("message head is too large"));
        }
        let n = from.read(&mut chunk)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        head.extend_from_slice(&chunk[..n]);
    }
}

fn is_header(line: &[u8], name: &str) -> bool {
    line.get(name.len()) == Some(&b':') && line[..name.len()].eq_ignore_ascii_case(name.as_bytes())
}

/// `head`'s header lines without the ones `drop` names, then `Connection: close`.
fn closing_head(first_line: &[u8], head: &[u8], drop: impl Fn(&[u8]) -> bool) -> Vec<u8> {
    let mut out = first_line.to_vec();
    out.extend_from_slice(b"\r\n");
    for line in head.split(|b| *b == b'\n').skip(1) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() || is_header(line, "connection") || is_header(line, "keep-alive") {
            continue;
        }
        if drop(line) {
            continue;
        }
        out.extend_from_slice(line);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    out
}

fn answer(mut client: &TcpStream, status: &str) -> io::Result<()> {
    client.write_all(
        format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes(),
    )?;
    client.shutdown(Shutdown::Write)
}

/// One connection: a `CONNECT` tunnel, or one plain `http://` request. A redirect is relayed,
/// never followed, so the next hop comes back here as a request of its own.
fn serve(slot: &Slot, client: TcpStream) -> io::Result<()> {
    let client = Arc::new(client);
    slot.hold(&client)?;
    client.set_read_timeout(Some(HEAD_TIMEOUT))?;
    let (head, early) = read_head(&client)?;
    client.set_read_timeout(None)?;
    let Ok(text) = std::str::from_utf8(&head) else {
        return answer(&client, BAD_REQUEST);
    };
    let mut parts = text.split("\r\n").next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return answer(&client, BAD_REQUEST);
    };

    if method == "CONNECT" {
        let Some((host, port)) = endpoint(target, None) else {
            return answer(&client, REFUSED);
        };
        let upstream = match slot.reach(&host, port) {
            Ok(upstream) => upstream,
            Err(status) => return answer(&client, status),
        };
        (&*client).write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
        (&*upstream).write_all(&early)?;
        return relay(client, upstream, false);
    }

    let Some(rest) = target
        .get(..7)
        .filter(|scheme| scheme.eq_ignore_ascii_case("http://"))
        .and_then(|_| target.get(7..))
    else {
        return answer(&client, REFUSED);
    };
    let at = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(at);
    let Some((host, port)) = endpoint(authority, Some(80)) else {
        return answer(&client, REFUSED);
    };
    let upstream = match slot.reach(&host, port) {
        Ok(upstream) => upstream,
        Err(status) => return answer(&client, status),
    };
    let slash = if path.starts_with('/') { "" } else { "/" };
    let first_line = format!("{method} {slash}{path} {version}\r\nHost: {authority}");
    let forwarded = closing_head(first_line.as_bytes(), &head, |line| {
        is_header(line, "host")
            || is_header(line, "expect")
            || line
                .get(..6)
                .is_some_and(|name| name.eq_ignore_ascii_case(b"proxy-"))
    });
    (&*upstream).write_all(&forwarded)?;
    (&*upstream).write_all(&early)?;
    relay(client, upstream, true)
}

/// Copies both directions until both end, or until neither has moved for [`IDLE_TIMEOUT`].
/// `rewrite_response` marks the answer of a plain request as the connection's last.
fn relay(
    client: Arc<TcpStream>,
    upstream: Arc<TcpStream>,
    rewrite_response: bool,
) -> io::Result<()> {
    let seen = Arc::new(Mutex::new(Instant::now()));
    let (done, finished) = mpsc::channel();
    let pumps = [
        (client.clone(), upstream.clone(), false),
        (upstream.clone(), client.clone(), rewrite_response),
    ];
    for (from, to, rewrite) in pumps {
        let (seen, done) = (seen.clone(), done.clone());
        thread::spawn(move || {
            if pump(&from, &to, rewrite, &seen).is_ok() {
                let _ = to.shutdown(Shutdown::Write);
            } else {
                let _ = from.shutdown(Shutdown::Both);
                let _ = to.shutdown(Shutdown::Both);
            }
            let _ = done.send(());
        });
    }
    drop(done);
    let mut ended = 0;
    while ended < 2 {
        match finished.recv_timeout(IDLE_CHECK) {
            Ok(()) => ended += 1,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if seen.lock().unwrap_or_else(|e| e.into_inner()).elapsed() > IDLE_TIMEOUT {
                    let _ = client.shutdown(Shutdown::Both);
                    let _ = upstream.shutdown(Shutdown::Both);
                }
            }
        }
    }
    Ok(())
}

fn pump(
    mut from: &TcpStream,
    mut to: &TcpStream,
    rewrite_response: bool,
    seen: &Mutex<Instant>,
) -> io::Result<()> {
    if rewrite_response {
        let (head, rest) = read_head(from)?;
        let status = head.split(|b| *b == b'\r').next().unwrap_or_default();
        to.write_all(&closing_head(status, &head, |_| false))?;
        to.write_all(&rest)?;
    }
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = match from.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        to.write_all(&chunk[..n])?;
        *seen.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;
    use std::sync::atomic::AtomicUsize;

    const PUBLIC: [u8; 4] = [93, 184, 216, 34];

    type Dialled = Arc<Mutex<Vec<SocketAddr>>>;

    /// A proxy whose names resolve through `resolve`; a connection to a vetted address is
    /// recorded and lands on `target`.
    fn proxy(
        resolve: impl Fn(&str) -> Vec<IpAddr> + Send + Sync + 'static,
        target: Option<SocketAddr>,
    ) -> (EgressProxy, Dialled) {
        let dialled = Dialled::default();
        let record = dialled.clone();
        let proxy = EgressProxy::start_with(
            strict_public_web_policy().with_resolver(resolve),
            Arc::new(move |addr| {
                record.lock().expect("record").push(addr);
                match target {
                    Some(target) => TcpStream::connect(target),
                    None => Err(io::ErrorKind::ConnectionRefused.into()),
                }
            }),
        )
        .expect("proxy");
        (proxy, dialled)
    }

    fn client(proxy: &EgressProxy) -> TcpStream {
        let stream = TcpStream::connect(proxy.addr).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("timeout");
        stream
    }

    fn exchange(proxy: &EgressProxy, request: &str) -> String {
        let mut stream = client(proxy);
        stream.write_all(request.as_bytes()).expect("send");
        let mut answer = String::new();
        stream.read_to_string(&mut answer).expect("answer");
        answer
    }

    /// A one-connection server: reads `expect` bytes or a head, reports them, sends `reply`.
    fn server(expect: Option<usize>, reply: &'static str) -> (SocketAddr, mpsc::Receiver<String>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (got, seen) = mpsc::channel();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let bytes = match expect {
                Some(n) => {
                    let mut bytes = vec![0; n];
                    stream.read_exact(&mut bytes).expect("read");
                    bytes
                }
                None => read_head(&stream).expect("head").0,
            };
            got.send(String::from_utf8_lossy(&bytes).into_owned())
                .expect("report");
            stream.write_all(reply.as_bytes()).expect("reply");
        });
        (addr, seen)
    }

    #[test]
    fn non_public_destinations_are_refused_before_any_connection() {
        let (proxy, dialled) = proxy(|_| vec![IpAddr::from([10, 1, 2, 3])], None);
        for host in [
            "127.0.0.1",
            "127.1",
            "[::1]",
            "localhost",
            "169.254.169.254",
            "10.0.0.1",
            "inner.example",
            "user@public.example",
        ] {
            for request in [
                format!("CONNECT {host}:443 HTTP/1.1\r\n\r\n"),
                format!("GET http://{host}/x HTTP/1.1\r\nHost: {host}\r\n\r\n"),
                format!("HEAD http://{host}:8080/x HTTP/1.1\r\n\r\n"),
            ] {
                let answer = exchange(&proxy, &request);
                assert!(answer.starts_with("HTTP/1.1 403"), "{request:?}: {answer}");
            }
        }
        assert!(dialled.lock().expect("record").is_empty());
    }

    #[test]
    fn a_name_that_turns_private_after_the_first_lookup_is_refused() {
        let lookups = Arc::new(AtomicUsize::new(0));
        let count = lookups.clone();
        let resolve = move |_: &str| match count.fetch_add(1, Ordering::SeqCst) {
            0 => vec![IpAddr::from(PUBLIC)],
            _ => vec![IpAddr::from([127, 0, 0, 1])],
        };
        // The check made before the tool starts sees the public answer.
        let before = strict_public_web_policy().with_resolver(resolve.clone());
        assert!(before.resolve_vetted("turns.example", 443).is_ok());
        let (proxy, dialled) = proxy(resolve, None);
        let answer = exchange(&proxy, "CONNECT turns.example:443 HTTP/1.1\r\n\r\n");
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
        assert!(dialled.lock().expect("record").is_empty());
    }

    #[test]
    fn a_request_is_forwarded_to_the_vetted_address_and_its_redirect_is_vetted_too() {
        let (target, seen) = server(
            None,
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1/inner\r\nContent-Length: 0\r\n\r\n",
        );
        let (proxy, dialled) = proxy(|_| vec![IpAddr::from(PUBLIC)], Some(target));
        let answer = exchange(
            &proxy,
            "GET http://public.example/a?b=1 HTTP/1.1\r\nHost: elsewhere\r\nProxy-Connection: keep-alive\r\nAccept: */*\r\n\r\n",
        );
        assert!(answer.starts_with("HTTP/1.1 302"), "{answer}");
        assert!(answer.contains("Connection: close\r\n"), "{answer}");
        assert_eq!(
            seen.recv_timeout(Duration::from_secs(10)).expect("request"),
            "GET /a?b=1 HTTP/1.1\r\nHost: public.example\r\nAccept: */*\r\nConnection: close\r\n\r\n"
        );
        let hop = exchange(&proxy, "GET http://127.0.0.1/inner HTTP/1.1\r\n\r\n");
        assert!(hop.starts_with("HTTP/1.1 403"), "{hop}");
        assert_eq!(
            *dialled.lock().expect("record"),
            [SocketAddr::from((PUBLIC, 80))]
        );
    }

    #[test]
    fn a_tunnel_carries_bytes_both_ways() {
        let (target, seen) = server(Some(4), "pong");
        let (proxy, dialled) = proxy(|_| vec![IpAddr::from(PUBLIC)], Some(target));
        let mut stream = client(&proxy);
        stream
            .write_all(b"CONNECT public.example:443 HTTP/1.1\r\n\r\n")
            .expect("send");
        let (head, _) = read_head(&stream).expect("established");
        assert!(head.starts_with(b"HTTP/1.1 200"));
        stream.write_all(b"ping").expect("send");
        let mut back = String::new();
        stream.read_to_string(&mut back).expect("reply");
        assert_eq!(back, "pong");
        assert_eq!(
            seen.recv_timeout(Duration::from_secs(10)).expect("bytes"),
            "ping"
        );
        assert_eq!(
            *dialled.lock().expect("record"),
            [SocketAddr::from((PUBLIC, 443))]
        );
    }

    #[test]
    fn a_dropped_proxy_stops_listening() {
        let (proxy, _) = proxy(|_| Vec::new(), None);
        let addr = proxy.addr;
        drop(proxy);
        assert!(TcpStream::connect_timeout(&addr, Duration::from_secs(2)).is_err());
    }

    #[test]
    fn a_bracketed_ipv6_host_without_a_port_takes_only_the_default() {
        // The last group reads like a port and is part of the address.
        let host = "2606:4700::443".to_string();
        assert_eq!(
            endpoint("[2606:4700::443]", Some(80)),
            Some((host.clone(), 80))
        );
        assert_eq!(endpoint("[2606:4700::443]", None), None);
        assert_eq!(endpoint("[2606:4700::443]:8443", None), Some((host, 8443)));
    }

    #[test]
    fn only_web_urls_reach_the_tool() {
        assert!(require_web_url("HTTPS://example.com/x").is_ok());
        for url in [
            "file:///etc/hosts",
            "ftp://example.com/",
            "-U",
            "example.com",
        ] {
            assert!(require_web_url(url).is_err(), "{url}");
        }
    }
}
