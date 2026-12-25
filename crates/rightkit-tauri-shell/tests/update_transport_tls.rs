//! The shipped updater transport (`TauriUpdateTransport`) over real sockets on 127.0.0.1 (TEST-04):
//! a certificate the system trusts is accepted, one it does not trust is refused, plain http is
//! refused, and no request reaches a host or port the policy does not list, so no authorization header
//! does either.
//!
//! The host policy allows only `https` on the default port, so the fixture is reached as the HTTP
//! proxy of `HTTP_PROXY` / `HTTPS_PROXY`: a name that exists nowhere is tunnelled to a loopback
//! listener, which answers `CONNECT` and then speaks TLS itself. The app's updater configuration
//! turns every `dangerous*` switch on, so a refusal is the transport's own doing.
//!
//! The transport takes no root certificate, and this test adds none to it. On Linux the system's
//! roots are read from `SSL_CERT_FILE` when it is set, so the test points that, for its own process
//! only, at a certificate made for this run. The accepted and untrusted-certificate cases run on
//! Linux only. On macOS and Windows the system judges the certificate: macOS searches the user's
//! keychain, and Windows may fetch its root list from the network, and a test must do neither. The
//! signature and download path is tested in `src/update/transport_socket_tests.rs`.
//!
//! `harness = false`: a Wry app must be built on the main thread on macOS, and the proxy
//! environment must be set before any other thread exists.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_tauri_shell::update::{
    BindingToken, ReleaseStatusView, RequestHeaders, TauriUpdateConfig, TauriUpdateTransport,
    TransportError, UpdateAuthority, UpdateCheckView, UpdateErrorCode, UpdateHost, UpdateHostError,
    UpdateHostPolicy, UpdatePolicy, UpdateRefusal, UpdateRoute, UpdateTransport,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use tauri::test::{mock_context, noop_assets};
use tauri::{Url, Wry};

const NAME: &str = "update_transport_refuses_untrusted_tls_plain_http_and_unlisted_hosts";
/// Its certificate is trusted by nobody.
const HOST: &str = "updates.rightkit.test";
/// Its certificate is the one root `SSL_CERT_FILE` names.
const TRUSTED_HOST: &str = "trusted.rightkit.test";
const SECRET: &str = "Bearer fixture-secret";
const WAIT: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_millis(500);

/// A self-signed certificate for `host`, made anew for each run, and its private key.
fn make_certificate(host: &str) -> (rcgen::Certificate, PrivateKeyDer<'static>) {
    let key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(vec![host.to_string()]).unwrap();
    // A name of its own, so that one fixture certificate is never taken for the other's issuer.
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, host);
    params.is_ca = rcgen::IsCa::ExplicitNoCa;
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let certificate = params.self_signed(&key).unwrap();
    (
        certificate,
        PrivateKeyDer::Pkcs8(key.serialize_der().into()),
    )
}

fn server_config(
    certificate: &rcgen::Certificate,
    key: PrivateKeyDer<'static>,
) -> Arc<rustls::ServerConfig> {
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![certificate.der().clone()], key)
    .unwrap();
    Arc::new(config)
}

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

fn answer(
    mut stream: TcpStream,
    untrusted: &Arc<rustls::ServerConfig>,
    trusted: &Arc<rustls::ServerConfig>,
) -> Option<Seen> {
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
    let config = if head.starts_with(&format!("CONNECT {TRUSTED_HOST}:443 ")) {
        trusted
    } else {
        untrusted
    };
    let connection = rustls::ServerConnection::new(config.clone()).ok()?;
    let mut tls = rustls::StreamOwned::new(connection, stream);
    let inner = read_head(&mut tls).map_err(|e| format!("{e:?}"));
    if let Ok(request) = &inner {
        if request.starts_with("GET /latest.json ") {
            let _ = tls.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
        } else if request.starts_with("GET /status.json ") {
            let _ = write!(
                tls,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{STATUS}",
                STATUS.len()
            );
        } else {
            let _ = tls.write_all(not_found);
        }
        tls.conn.send_close_notify();
        let _ = tls.flush();
    }
    Some(Seen {
        head,
        tls: Some(inner),
    })
}

/// The release status served to an accepted request.
const STATUS: &str = r#"{"schema":1,"appKey":"fixture","platform":null,"patchVersion":null,"updateVersion":"9.9.9"}"#;

/// Makes `certificate` the only root this process's platform verifier reads (Linux; see the module
/// docs). Called before the first other thread starts. The file lives as long as the returned value.
fn trust_only(certificate: &rcgen::Certificate) -> tempfile::NamedTempFile {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(certificate.pem().as_bytes()).unwrap();
    file.flush().unwrap();
    std::env::set_var("SSL_CERT_FILE", file.path());
    std::env::remove_var("SSL_CERT_DIR");
    file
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

struct Server {
    port: u16,
    seen: Receiver<Seen>,
    /// The certificate of [`HOST`].
    untrusted: CertificateDer<'static>,
    /// Keeps the file `SSL_CERT_FILE` names; `None` where the system does not read it.
    _trust: Option<tempfile::NamedTempFile>,
}

fn serve() -> Server {
    let (certificate, key) = make_certificate(HOST);
    let untrusted = server_config(&certificate, key);
    let (trusted_certificate, key) = make_certificate(TRUSTED_HOST);
    let trusted = server_config(&trusted_certificate, key);
    let trust = JUDGES_CERTIFICATES.then(|| trust_only(&trusted_certificate));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    use_as_proxy(port);
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if let Some(seen) = answer(stream, &untrusted, &trusted) {
                if send.send(seen).is_err() {
                    break;
                }
            }
        }
    });
    Server {
        port,
        seen: receive,
        untrusted: certificate.der().clone(),
        _trust: trust,
    }
}

/// The fixture itself works: a client that does trust the certificate completes a request through it.
fn control(port: u16, seen: &Receiver<Seen>, certificate: CertificateDer<'static>) {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(certificate).unwrap();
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

/// One connection was tunnelled to the trusted host and the handshake completed: the request for
/// `path` was read inside TLS, and nothing secret went ahead of it in clear text. Returns it.
fn assert_accepted(seen: &Receiver<Seen>, path: &str) -> String {
    let got = seen.recv_timeout(WAIT).expect("no connection was made");
    assert!(
        got.head
            .starts_with(&format!("CONNECT {TRUSTED_HOST}:443 ")),
        "{got:?}"
    );
    assert!(!got.head.contains(SECRET), "{got:?}");
    match &got.tls {
        Some(Ok(request)) if request.starts_with(&format!("GET {path} ")) => request.clone(),
        _ => panic!("no request for {path} inside TLS: {got:?}"),
    }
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

/// `check` through the public host; returns the answer and the URLs the authority was asked for.
fn run_check(
    app: &tauri::App<Wry>,
    endpoint: &str,
) -> (Result<UpdateCheckView, UpdateHostError>, Vec<String>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let hosts = UpdateHostPolicy::new([HOST, TRUSTED_HOST], [HOST, TRUSTED_HOST]).unwrap();
    let mut policy = UpdatePolicy::new(hosts);
    policy.allow_managed_install = true;
    let host = UpdateHost::new(policy, Licensed(asked.clone()), transport(app, endpoint)).unwrap();
    let result = host.check();
    let asked = asked.lock().unwrap().clone();
    (result, asked)
}

/// A check that must fail; returns the error and the URLs the authority was asked for.
fn check(app: &tauri::App<Wry>, endpoint: &str) -> (UpdateErrorCode, Vec<String>) {
    let (result, asked) = run_check(app, endpoint);
    let error = match result {
        Ok(view) => panic!("{endpoint} was accepted: {view:?}"),
        Err(error) => error,
    };
    (error.code, asked)
}

fn main() {
    let server = serve();
    let (port, seen) = (server.port, &server.seen);

    control(port, seen, server.untrusted.clone());
    let app = app();

    // The manifest check over TLS with an untrusted certificate, despite the dangerous switches.
    let endpoint = format!("https://{HOST}/latest.json");
    if JUDGES_CERTIFICATES {
        let (code, asked) = check(&app, &endpoint);
        assert_eq!(code, UpdateErrorCode::Network);
        assert_eq!(asked, vec![endpoint]);
        assert_rejected_certificate(seen);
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
        assert_silent(seen);
    }

    // The release-status read builds its own client with the same policy.
    let transport = transport(&app, &format!("https://{HOST}/latest.json"));
    if JUDGES_CERTIFICATES {
        let url = Url::parse(&format!("https://{HOST}/status.json")).unwrap();
        assert_eq!(transport.release_status(&url), Err(TransportError::Network));
        assert_rejected_certificate(seen);
    }

    let url = Url::parse(&format!("http://{HOST}/status.json")).unwrap();
    assert_eq!(transport.release_status(&url), Err(TransportError::Network));
    assert_silent(seen);

    // A trusted certificate is accepted: the check and the release-status read both get their
    // answer through TLS, and the check's authorization header arrives inside it.
    if JUDGES_CERTIFICATES {
        let endpoint = format!("https://{TRUSTED_HOST}/latest.json");
        let (result, asked) = run_check(&app, &endpoint);
        let view = result.expect("a trusted certificate was refused");
        assert!(!view.available, "{view:?}");
        assert_eq!(asked, vec![endpoint]);
        let request = assert_accepted(seen, "/latest.json");
        assert!(
            request.contains(&format!("authorization: {SECRET}\r\n")),
            "{request}"
        );

        let url = Url::parse(&format!("https://{TRUSTED_HOST}/status.json")).unwrap();
        assert_eq!(
            transport.release_status(&url),
            Ok(ReleaseStatusView {
                schema: 1,
                app_key: "fixture".into(),
                platform: None,
                patch_version: None,
                update_version: Some("9.9.9".into()),
            })
        );
        let request = assert_accepted(seen, "/status.json");
        assert!(!request.contains(SECRET), "{request}");
    }

    println!("test {NAME} ... ok");
}
