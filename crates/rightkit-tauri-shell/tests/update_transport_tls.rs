//! The shipped updater transport (`TauriUpdateTransport`) over real sockets on 127.0.0.1 (TEST-04):
//! a certificate the system does not trust is refused, plain http is refused, and no request reaches
//! a host or port the policy does not list, so no authorization header does either.
//!
//! The host policy allows only `https` on the default port, so the fixture is reached as the HTTP
//! proxy of `HTTP_PROXY` / `HTTPS_PROXY`: a name that exists nowhere is tunnelled to a loopback
//! listener, which answers `CONNECT` and then speaks TLS itself. The app's updater configuration
//! turns every `dangerous*` switch on, so a refusal is the transport's own doing.
//!
//! Not covered here: an accepted TLS request. That needs the client to trust the fixture, and the
//! transport takes no root certificate. The signature and download path is tested in
//! `src/update/transport_socket_tests.rs`. The two untrusted-certificate cases run on Linux only. On
//! macOS and Windows the system judges the certificate: macOS searches the user's keychain, and
//! Windows may fetch its root list from the network, and a test must do neither.
//!
//! `harness = false`: a Wry app must be built on the main thread on macOS, and the proxy
//! environment must be set before any other thread exists.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_tauri_shell::update::{
    BindingToken, RequestHeaders, TauriUpdateConfig, TauriUpdateTransport, TransportError,
    UpdateAuthority, UpdateErrorCode, UpdateHost, UpdateHostPolicy, UpdatePolicy, UpdateRefusal,
    UpdateRoute, UpdateTransport,
};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use tauri::test::{mock_context, noop_assets};
use tauri::{Url, Wry};

const NAME: &str = "update_transport_refuses_untrusted_tls_plain_http_and_unlisted_hosts";
const HOST: &str = "updates.rightkit.test";
const SECRET: &str = "Bearer fixture-secret";
const WAIT: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_millis(500);

// A throwaway self-signed certificate for this test only, valid until 2126, made with:
// openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -noenc -days 36500
//   -subj /CN=updates.rightkit.test
//   -addext subjectAltName=DNS:updates.rightkit.test,IP:127.0.0.1
//   -addext basicConstraints=critical,CA:FALSE -addext extendedKeyUsage=serverAuth
const CERT: &str = "-----BEGIN CERTIFICATE-----
MIIBsDCCAVagAwIBAgIUFvTTQ4mr/xsfZK6elhWVAwM0l2YwCgYIKoZIzj0EAwIw
IDEeMBwGA1UEAwwVdXBkYXRlcy5yaWdodGtpdC50ZXN0MCAXDTI2MTIyMzIyMTMy
NVoYDzIxMjYxMTI5MjIxMzI1WjAgMR4wHAYDVQQDDBV1cGRhdGVzLnJpZ2h0a2l0
LnRlc3QwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAARYYuHxYE/d3kM9eR80uBpP
AR/LBxd6dL3SLUi6wNcgk2w4qX0slN+XGYsyb3spf+WKaUi1YmkjlfTsQME9QX2F
o2wwajAdBgNVHQ4EFgQUv6WvpWdXPY/mqf8amLc9XnuRHVswJgYDVR0RBB8wHYIV
dXBkYXRlcy5yaWdodGtpdC50ZXN0hwR/AAABMAwGA1UdEwEB/wQCMAAwEwYDVR0l
BAwwCgYIKwYBBQUHAwEwCgYIKoZIzj0EAwIDSAAwRQIhAP4kzmrfQVo9fKFX8hHp
UaZWHOSkL/6R55gqW17IHBgpAiBbcTauMHmWvI5f0FOfieXuKk34g3DfLXeOkFW4
/Z6llg==
-----END CERTIFICATE-----
";
const KEY: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgmd31FYXAZkzgz60J
yEhqRTzW+5lYroNaSrfLDv4ZsfqhRANCAARYYuHxYE/d3kM9eR80uBpPAR/LBxd6
dL3SLUi6wNcgk2w4qX0slN+XGYsyb3spf+WKaUi1YmkjlfTsQME9QX2F
-----END PRIVATE KEY-----
";
/// A well formed minisign public key; no download happens here, so nothing is verified with it.
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXkgRkVERkNGNjI1NENCRTI0QgpSV1JMNHN0VVlzL2YvdFFaeFc4b0gyRVM5ckVIY3hwUmw1ZWNyNk9OUldJT29QY2g2OWJQZVJPQQo=";

/// What one connection to the loopback server carried.
#[derive(Debug)]
struct Seen {
    /// The clear-text request head: `CONNECT host:443`, or a whole plain-http request.
    head: String,
    /// After `CONNECT`: the request read inside TLS, or why the handshake failed.
    tls: Option<Result<String, String>>,
}

fn read_head(stream: &mut impl Read) -> std::io::Result<String> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte)?;
        head.push(byte[0]);
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

fn answer(mut stream: TcpStream, config: Arc<rustls::ServerConfig>) -> Option<Seen> {
    stream.set_read_timeout(Some(WAIT)).ok()?;
    let head = read_head(&mut stream).ok()?;
    let not_found = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    if !head.starts_with("CONNECT ") {
        let _ = stream.write_all(not_found);
        return Some(Seen { head, tls: None });
    }
    stream
        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .ok()?;
    let connection = rustls::ServerConnection::new(config).ok()?;
    let mut tls = rustls::StreamOwned::new(connection, stream);
    let inner = read_head(&mut tls).map_err(|e| format!("{e:?}"));
    if inner.is_ok() {
        let _ = tls.write_all(not_found);
        tls.conn.send_close_notify();
        let _ = tls.flush();
    }
    Some(Seen {
        head,
        tls: Some(inner),
    })
}

/// Whether this system may be asked to judge the fixture's certificate (see the module docs).
const JUDGES_CERTIFICATES: bool = cfg!(target_os = "linux");

/// Sends this process's requests to the fixture. Called before the first other thread starts.
fn use_as_proxy(port: u16) {
    let proxy = format!("http://127.0.0.1:{port}");
    for name in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
        std::env::set_var(name, &proxy);
    }
    for name in ["NO_PROXY", "no_proxy", "ALL_PROXY", "all_proxy"] {
        std::env::set_var(name, "");
    }
    std::env::remove_var("REQUEST_METHOD");
}

fn serve() -> (u16, Receiver<Seen>) {
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from_pem_slice(CERT.as_bytes()).unwrap()],
        PrivateKeyDer::from_pem_slice(KEY.as_bytes()).unwrap(),
    )
    .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    use_as_proxy(port);
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if let Some(seen) = answer(stream, config.clone()) {
                if send.send(seen).is_err() {
                    break;
                }
            }
        }
    });
    (port, receive)
}

/// The fixture itself works: a client that does trust the certificate completes a request through it.
fn control(port: u16, seen: &Receiver<Seen>) {
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(CERT.as_bytes()).unwrap())
        .unwrap();
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    write!(stream, "CONNECT {HOST}:443 HTTP/1.1\r\n\r\n").unwrap();
    assert!(read_head(&mut stream).unwrap().starts_with("HTTP/1.1 200"));
    let name = ServerName::try_from(HOST).unwrap();
    let connection = rustls::ClientConnection::new(Arc::new(config), name).unwrap();
    let mut tls = rustls::StreamOwned::new(connection, stream);
    write!(tls, "GET /control HTTP/1.1\r\nHost: {HOST}\r\n\r\n").unwrap();
    assert!(read_head(&mut tls).unwrap().starts_with("HTTP/1.1 404"));
    let first = seen.recv_timeout(WAIT).unwrap();
    assert!(
        matches!(&first.tls, Some(Ok(request)) if request.starts_with("GET /control")),
        "{first:?}"
    );
}

/// One connection was tunnelled, the client rejected the certificate, and nothing secret was sent.
fn assert_rejected_certificate(seen: &Receiver<Seen>) {
    let got = seen.recv_timeout(WAIT).expect("no connection was made");
    assert!(
        got.head.starts_with(&format!("CONNECT {HOST}:443 ")),
        "{got:?}"
    );
    assert!(!got.head.contains(SECRET), "{got:?}");
    assert!(
        matches!(&got.tls, Some(Err(why)) if why.contains("AlertReceived")),
        "the client did not reject the certificate: {got:?}"
    );
    while seen.recv_timeout(QUIET).is_ok() {}
}

fn assert_silent(seen: &Receiver<Seen>) {
    let got = seen.recv_timeout(QUIET);
    assert!(got.is_err(), "a request left the process: {got:?}");
}

/// Hands out the secret for every URL it is asked about, and records which those were.
struct Licensed(Arc<Mutex<Vec<String>>>);

impl UpdateAuthority for Licensed {
    fn begin(&self, _route: UpdateRoute) -> Result<BindingToken, UpdateRefusal> {
        Ok(BindingToken::new(()))
    }
    fn with_release(&self, binding: &BindingToken, _release_id: &str) -> BindingToken {
        binding.clone()
    }
    fn validate(&self, _binding: &BindingToken) -> Result<(), UpdateRefusal> {
        Ok(())
    }
    fn authorize(
        &self,
        _binding: &BindingToken,
        url: &Url,
    ) -> Result<RequestHeaders, UpdateRefusal> {
        self.0.lock().unwrap().push(url.to_string());
        Ok(RequestHeaders::new(vec![(
            "authorization".into(),
            SECRET.into(),
        )]))
    }
}

fn app() -> tauri::App<Wry> {
    let mut context: tauri::Context<Wry> = mock_context(noop_assets());
    context.config_mut().plugins.0.insert(
        "updater".into(),
        serde_json::json!({
            "pubkey": PUBKEY,
            "dangerousInsecureTransportProtocol": true,
            "dangerousAcceptInvalidCerts": true,
            "dangerousAcceptInvalidHostnames": true,
        }),
    );
    tauri::Builder::<Wry>::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap()
}

fn transport(app: &tauri::App<Wry>, endpoint: &str) -> TauriUpdateTransport {
    TauriUpdateTransport::new(
        app.handle().clone(),
        TauriUpdateConfig {
            endpoint: Url::parse(endpoint).unwrap(),
            public_key: PUBKEY.into(),
            timeout: WAIT,
            check_timeout: WAIT,
        },
    )
    .unwrap()
}

/// `check` through the public host; returns the error and the URLs the authority was asked for.
fn check(app: &tauri::App<Wry>, endpoint: &str) -> (UpdateErrorCode, Vec<String>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let mut policy = UpdatePolicy::new(UpdateHostPolicy::new([HOST], [HOST]).unwrap());
    policy.allow_managed_install = true;
    let host = UpdateHost::new(policy, Licensed(asked.clone()), transport(app, endpoint)).unwrap();
    let error = match host.check() {
        Ok(view) => panic!("{endpoint} was accepted: {view:?}"),
        Err(error) => error,
    };
    let asked = asked.lock().unwrap().clone();
    (error.code, asked)
}

fn main() {
    let (port, seen) = serve();

    control(port, &seen);
    let app = app();

    // The manifest check over TLS with an untrusted certificate, despite the dangerous switches.
    let endpoint = format!("https://{HOST}/latest.json");
    if JUDGES_CERTIFICATES {
        let (code, asked) = check(&app, &endpoint);
        assert_eq!(code, UpdateErrorCode::Network);
        assert_eq!(asked, vec![endpoint]);
        assert_rejected_certificate(&seen);
    }

    // Plain http, an unlisted host and an explicit port: refused before a connection is made, and
    // the authority is never asked for a header.
    for endpoint in [
        format!("http://{HOST}/latest.json"),
        "https://evil.rightkit.test/latest.json".to_owned(),
        format!("https://{HOST}:8443/latest.json"),
        format!("https://127.0.0.1:{port}/latest.json"),
    ] {
        let (code, asked) = check(&app, &endpoint);
        assert_eq!(code, UpdateErrorCode::Unknown, "{endpoint}");
        assert!(asked.is_empty(), "{endpoint}: {asked:?}");
        assert_silent(&seen);
    }

    // The release-status read builds its own client with the same policy.
    let transport = transport(&app, &format!("https://{HOST}/latest.json"));
    if JUDGES_CERTIFICATES {
        let url = Url::parse(&format!("https://{HOST}/status.json")).unwrap();
        assert_eq!(transport.release_status(&url), Err(TransportError::Network));
        assert_rejected_certificate(&seen);
    }

    let url = Url::parse(&format!("http://{HOST}/status.json")).unwrap();
    assert_eq!(transport.release_status(&url), Err(TransportError::Network));
    assert_silent(&seen);

    println!("test {NAME} ... ok");
}
