//! The manifest, download and signature path of the shipped transport over real loopback sockets
//! (TEST-04): a real `Updater::check` of tauri-plugin-updater, then this module's
//! `download_verified`, which is what `TauriUpdateTransport::download` runs. Nothing is installed.
//!
//! The one difference from the shipped path is plain http, which the app configuration here allows:
//! the transport's client takes no test certificate. TLS refusals are in
//! `tests/update_transport_tls.rs`.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};

use super::*;

// Fixtures: `minisign -G -W`, then `minisign -S -t fixture` over ARTIFACT, base64 of each file as
// Tauri carries them. SIGNATURE is by the key of PUBKEY; OTHER_KEY_SIGNATURE is by a second key.
const ARTIFACT: &[u8] = b"rightkit update transport fixture artifact\n";
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXkgRkVERkNGNjI1NENCRTI0QgpSV1JMNHN0VVlzL2YvdFFaeFc4b0gyRVM5ckVIY3hwUmw1ZWNyNk9OUldJT29QY2g2OWJQZVJPQQo=";
const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1pbmlzaWduIHNlY3JldCBrZXkKUlVSTDRzdFVZcy9mL24weTN3dG4wYjF4WEE2bWovMm16N0pXOGRhUTFMUS9jUG9FNzkwY052Zk5hOW5Dc0Q3czRCM2xlMVBlTXJKNjBZUkQvc3N0a0RnMWlOWmpxekRCbkF3PQp0cnVzdGVkIGNvbW1lbnQ6IGZpeHR1cmUKekd4d0JNRHA1MWVMWDk4bjZWQnJKZXl4RWllYkcwU3dLR2pJRVVpV3duSzhERXc2bURkM0R4ZlJ6TVYxM0YwS0lVOWx4RUtBc1Z2cFVRU0VqOGFaQnc9PQo=";
const OTHER_KEY_SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1pbmlzaWduIHNlY3JldCBrZXkKUlVUM01zVHhEa0lBME1GbHMyamNsbVVLaVcvS2xVTlpzeG5QaDJtbWZxYzZIRVhnY0R3bW54eVFYUVo1RHkvMWtKeGVhSHRZaDBBVHdpZkZlSnVLdFNibGlwZkVTMHhIUXdFPQp0cnVzdGVkIGNvbW1lbnQ6IGZpeHR1cmUKeW5xTCttWU9BNC8xTkhlYktka0NYOW9MaG1XeXViMzNSUUQraCtCM05PSHI0ang2NWtkZHFNRjFkL2V3WUFjNDRCN1ZLL1VpdWoyS3dwRFNaajlPRFE9PQo=";
const SECRET: &str = "Bearer fixture-secret";
const DEADLINE: Duration = Duration::from_secs(10);

/// What the artifact route answers.
enum Artifact {
    Body(Vec<u8>),
    /// Announces the whole length, sends half and closes.
    ShortOfLength,
    /// Sends half with no length and closes, so only the signature can tell.
    ShortWithoutLength,
    RedirectTo(String),
}

struct Server {
    base: String,
    /// The head of every request received.
    requests: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

fn response(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {status}\r\n{headers}Connection: close\r\n\r\n").into_bytes();
    out.extend_from_slice(body);
    out
}

fn with_length(body: &[u8]) -> Vec<u8> {
    response(
        "200 OK",
        &format!("Content-Length: {}\r\n", body.len()),
        body,
    )
}

/// `/latest.json` announces 9.9.9 signed with `signature`; `/artifact` answers as `artifact` says.
fn serve(signature: &str, artifact: Artifact) -> Server {
    let signature = signature.to_owned();
    listen(move |base, head| {
        let half = &ARTIFACT[..ARTIFACT.len() / 2];
        if head.starts_with("GET /latest.json ") {
            return with_length(&manifest(&format!("{base}/artifact"), &signature));
        }
        match &artifact {
            Artifact::Body(body) => with_length(body),
            Artifact::ShortOfLength => response(
                "200 OK",
                &format!("Content-Length: {}\r\n", ARTIFACT.len()),
                half,
            ),
            Artifact::ShortWithoutLength => response("200 OK", "", half),
            Artifact::RedirectTo(to) => redirect(to),
        }
    })
}

fn manifest(url: &str, signature: &str) -> Vec<u8> {
    serde_json::json!({ "version": "9.9.9", "tier": "patch", "url": url, "signature": signature })
        .to_string()
        .into_bytes()
}

fn redirect(to: &str) -> Vec<u8> {
    response(
        "302 Found",
        &format!("Location: {to}\r\nSet-Cookie: session=fixture; Path=/\r\nContent-Length: 0\r\n"),
        b"",
    )
}

/// A server whose every answer is `answer(its own address, the request's head)`.
fn listen(answer: impl Fn(&str, &str) -> Vec<u8> + Send + 'static) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let own = base.clone();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let log = requests.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(DEADLINE));
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            let out = answer(&own, &head);
            log.lock().unwrap().push(head);
            let _ = stream.write_all(&out);
        }
    });
    Server { base, requests }
}

fn app() -> tauri::App<MockRuntime> {
    let mut context = mock_context(noop_assets());
    context.config_mut().plugins.0.insert(
        "updater".into(),
        serde_json::json!({ "pubkey": PUBKEY, "dangerousInsecureTransportProtocol": true }),
    );
    mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap()
}

/// A real manifest check against `server`. The download it leads to runs the transport's
/// `client_policy` when `strict` is set, else its redirect policy alone.
fn check(app: &tauri::App<MockRuntime>, server: &Server, strict: &Arc<AtomicBool>) -> Update {
    let strict = strict.clone();
    let updater = app
        .handle()
        .updater_builder()
        .endpoints(vec![
            Url::parse(&format!("{}/latest.json", server.base)).unwrap()
        ])
        .unwrap()
        .pubkey(PUBKEY)
        .no_proxy()
        .timeout(DEADLINE)
        .configure_client(move |client| {
            if strict.load(Ordering::SeqCst) {
                client_policy(client)
            } else {
                client.redirect(redirect_policy())
            }
        })
        .build()
        .unwrap();
    let mut update = tauri::async_runtime::block_on(updater.check())
        .unwrap()
        .expect("9.9.9 is offered");
    update.headers = request_headers(&RequestHeaders::new(vec![(
        "authorization".into(),
        SECRET.into(),
    )]))
    .unwrap();
    update
}

fn download(update: &Update) -> Result<Vec<u8>, TransportError> {
    tauri::async_runtime::block_on(download_verified(update, DEADLINE, &mut |_, _| true))
}

fn fetch(signature: &str, artifact: Artifact) -> Result<Vec<u8>, TransportError> {
    let app = app();
    let server = serve(signature, artifact);
    let update = check(&app, &server, &Arc::default());
    let result = download(&update);
    assert_eq!(server.requests().len(), 2, "manifest, then artifact");
    result
}

#[test]
fn a_signed_manifest_and_artifact_are_accepted() {
    let app = app();
    let server = serve(SIGNATURE, Artifact::Body(ARTIFACT.to_vec()));
    let update = check(&app, &server, &Arc::default());
    let release = release_info(&update).unwrap();
    assert_eq!(release.version, "9.9.9");
    assert_eq!(release.kind, UpdateKind::Patch);
    assert_eq!(download(&update).unwrap(), ARTIFACT);
    let requests = server.requests();
    assert!(requests[1].starts_with("GET /artifact "), "{requests:?}");
    assert!(requests[1].contains(SECRET), "{requests:?}");
}

#[test]
fn a_changed_artifact_or_a_wrong_signature_yields_no_bytes() {
    let mut changed = ARTIFACT.to_vec();
    changed[0] ^= 1;
    assert_eq!(
        fetch(SIGNATURE, Artifact::Body(changed)),
        Err(TransportError::Verify)
    );
    assert_eq!(
        fetch(OTHER_KEY_SIGNATURE, Artifact::Body(ARTIFACT.to_vec())),
        Err(TransportError::Verify)
    );
}

#[test]
fn a_truncated_body_yields_no_bytes() {
    assert_eq!(
        fetch(SIGNATURE, Artifact::ShortOfLength),
        Err(TransportError::Network)
    );
    assert_eq!(
        fetch(SIGNATURE, Artifact::ShortWithoutLength),
        Err(TransportError::Verify)
    );
}

#[test]
fn a_redirected_download_is_refused_and_the_header_stays_with_the_first_host() {
    let other = serve(SIGNATURE, Artifact::Body(ARTIFACT.to_vec()));
    let to = format!("{}/artifact", other.base);
    assert_eq!(
        fetch(SIGNATURE, Artifact::RedirectTo(to)),
        Err(TransportError::Network)
    );
    assert!(other.requests().is_empty(), "the redirect was followed");
}

#[test]
fn the_download_client_refuses_plain_http() {
    let app = app();
    let server = serve(SIGNATURE, Artifact::Body(ARTIFACT.to_vec()));
    let strict = Arc::new(AtomicBool::new(false));
    let update = check(&app, &server, &strict);
    strict.store(true, Ordering::SeqCst);
    assert_eq!(download(&update), Err(TransportError::Network));
    assert_eq!(
        server.requests().len(),
        1,
        "only the manifest was requested"
    );
}

/// The redirects of the GitHub source. Two servers stand in for GitHub's two hosts, under their real names.
#[cfg(feature = "update-free")]
mod github {
    use super::super::super::github::follow_only;
    use super::*;

    const GITHUB: &str = "github.com";
    const FILES: &str = "release-assets.githubusercontent.com";
    const LOOKALIKES: [&str; 3] = [
        "example.com",
        "release-assets.githubusercontent.com.example.com",
        "raw.githubusercontent.com",
    ];

    fn port(server: &Server) -> u16 {
        Url::parse(&server.base).unwrap().port().unwrap()
    }

    /// The host that keeps the files.
    fn files(signature: &'static str, github_port: Arc<Mutex<u16>>) -> Server {
        listen(move |_, head| {
            if head.starts_with("GET /latest.json ") {
                let github = *github_port.lock().unwrap();
                let url = format!("http://{GITHUB}:{github}/download/v9.9.9/app");
                with_length(&manifest(&url, signature))
            } else {
                with_length(ARTIFACT)
            }
        })
    }

    struct Hosts {
        github: Server,
        files: Server,
    }

    /// `github.com`: the feed takes two redirects as it does there, and `/direct.json` none. The app's file goes to
    /// `host` on the port of the files' server, after `extra` more redirects.
    fn hosts(signature: &'static str, host: &'static str, extra: usize) -> Hosts {
        let github_port = Arc::new(Mutex::new(0));
        let files = files(signature, github_port.clone());
        let at = port(&files);
        let github = listen(move |base, head| {
            let own = format!(
                "http://{GITHUB}:{}",
                Url::parse(base).unwrap().port().unwrap()
            );
            let path = head.split(' ').nth(1).unwrap_or_default();
            match path {
                "/direct.json" => {
                    with_length(&manifest(&format!("{own}/download/v9.9.9/app"), signature))
                }
                "/latest/download/latest.json" => {
                    redirect(&format!("{own}/download/v9.9.9/latest.json"))
                }
                "/download/v9.9.9/latest.json" => {
                    redirect(&format!("http://{FILES}:{at}/latest.json"))
                }
                _ => {
                    let done = path.matches("/again").count();
                    if done < extra {
                        redirect(&format!("{own}{path}/again"))
                    } else {
                        redirect(&format!("http://{host}:{at}/app"))
                    }
                }
            }
        });
        *github_port.lock().unwrap() = port(&github);
        Hosts { github, files }
    }

    impl Hosts {
        /// What an app gets that reads `path` and allows redirects over `scheme`, or none without one.
        fn update(
            &self,
            path: &str,
            scheme: Option<&'static str>,
        ) -> Result<Vec<u8>, TransportError> {
            let app = app();
            let (github, files) = (port(&self.github), port(&self.files));
            let updater = app
                .handle()
                .updater_builder()
                .endpoints(vec![
                    Url::parse(&format!("http://{GITHUB}:{github}{path}")).unwrap()
                ])
                .unwrap()
                .pubkey(PUBKEY)
                .no_proxy()
                .timeout(DEADLINE)
                .configure_client(move |client| {
                    let policy = match scheme {
                        Some(scheme) => follow_only(
                            scheme,
                            vec![format!("{GITHUB}:{github}"), format!("{FILES}:{files}")],
                        ),
                        None => redirect_policy(),
                    };
                    // Every name leads here, so that a redirect wrongly followed is seen.
                    LOOKALIKES
                        .iter()
                        .chain(&[GITHUB, FILES])
                        .fold(client.referer(false).redirect(policy), |client, name| {
                            client.resolve(name, ([127, 0, 0, 1], 0).into())
                        })
                })
                .build()
                .unwrap();
            let update = tauri::async_runtime::block_on(updater.check())
                .map_err(map_plugin_error)?
                .expect("9.9.9 is offered");
            download(&update)
        }
    }

    #[test]
    fn a_release_is_fetched_through_githubs_redirects_and_nothing_goes_with_them() {
        let hosts = hosts(SIGNATURE, FILES, 0);
        assert_eq!(
            hosts
                .update("/latest/download/latest.json", Some("http"))
                .unwrap(),
            ARTIFACT
        );
        let (github, files) = (hosts.github.requests(), hosts.files.requests());
        assert_eq!((github.len(), files.len()), (3, 2), "{github:?} {files:?}");
        for head in github.iter().chain(&files) {
            let head = head.to_ascii_lowercase();
            for name in ["authorization", "cookie", "referer"] {
                assert!(!head.contains(&format!("\r\n{name}:")), "{head}");
            }
        }
    }

    #[test]
    fn a_file_signed_with_another_key_is_refused_after_a_good_redirect() {
        let hosts = hosts(OTHER_KEY_SIGNATURE, FILES, 0);
        assert_eq!(
            hosts.update("/direct.json", Some("http")),
            Err(TransportError::Verify)
        );
        assert_eq!(hosts.files.requests().len(), 1, "the file was not fetched");
    }

    /// The refused download asks GitHub `asked` times, and the other host never.
    fn refused(hosts: &Hosts, path: &str, scheme: Option<&'static str>, asked: usize) {
        assert_eq!(hosts.update(path, scheme), Err(TransportError::Network));
        assert_eq!(hosts.github.requests().len(), asked);
        assert!(
            hosts.files.requests().is_empty(),
            "the redirect was followed"
        );
    }

    #[test]
    fn a_redirect_to_another_host_is_not_followed() {
        for host in LOOKALIKES {
            refused(&hosts(SIGNATURE, host, 0), "/direct.json", Some("http"), 2);
        }
    }

    #[test]
    fn a_redirect_to_plain_http_is_not_followed() {
        refused(
            &hosts(SIGNATURE, FILES, 0),
            "/latest/download/latest.json",
            Some("https"),
            1,
        );
    }

    #[test]
    fn one_redirect_too_many_is_not_followed() {
        // The feed's two redirects are followed in the first test; here the third would reach the files.
        refused(&hosts(SIGNATURE, FILES, 2), "/direct.json", Some("http"), 4);
    }

    #[test]
    fn every_other_source_still_follows_none() {
        refused(&hosts(SIGNATURE, FILES, 0), "/direct.json", None, 2);
    }
}
