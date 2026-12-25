//! Admission, network policy, profile isolation and process ownership against real headless
//! Chrome for Testing and loopback servers this file starts. A server counts the requests that
//! reach it, so "refused" means the server never saw one, and every refusal runs next to an
//! allowed request to the same server.
//!
//! Each session runs on a temporary profile directory that is removed when the session closes.
use rightkit_browser::{
    ActionKind, AddressClass, AdmissionHook, BlockReason, BrowserError, BrowserEvent,
    BrowserSession, Decision, LaunchOptions, LifecycleKind, NetworkPolicy, PolicyDecision, Target,
};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Every test here drives a real Chrome for Testing, resolved through the shared resolver.
/// Locally, without one the test prints a SKIP line and returns; `RIGHTKIT_REQUIRE_ASSETS=1`
/// or `GITHUB_ACTIONS=true` turns the gap into a failure.
macro_rules! need_chrome {
    ($test:literal) => {
        if let Err(e) = rightkit_browser::chrome_for_testing_path(None) {
            let assets_required =
                std::env::var_os("RIGHTKIT_REQUIRE_ASSETS").is_some_and(|v| v == "1");
            let github_actions = std::env::var_os("GITHUB_ACTIONS").is_some_and(|v| v == "true");
            if assets_required || github_actions {
                panic!("{}: {e}", $test);
            }
            println!("[browser] SKIP {}: {e}", $test);
            return;
        }
    };
}

/// Each test drives real Chrome processes and asserts on process lifetimes; run them one at a
/// time so parallel browsers cannot starve each other.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A loopback server this file starts. `hits` counts the requests that reached it, per path;
/// `accepted` counts its TCP connections, whether or not they carried a request.
struct Fixture {
    port: u16,
    accepted: Arc<AtomicUsize>,
    hits: Arc<Mutex<HashMap<String, usize>>>,
}

impl Fixture {
    /// `redirect_to` answers `/redir`; `secret` is the origin the pages below load from.
    fn start(redirect_to: Option<String>, secret: Option<String>) -> Fixture {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits: Arc<Mutex<HashMap<String, usize>>> = Arc::default();
        let counted = hits.clone();
        let accepted: Arc<AtomicUsize> = Arc::default();
        let connections = accepted.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                connections.fetch_add(1, Ordering::SeqCst);
                let (counted, redirect_to, secret) =
                    (counted.clone(), redirect_to.clone(), secret.clone());
                std::thread::spawn(move || serve_one(stream, &counted, redirect_to, secret));
            }
        });
        Fixture {
            port,
            accepted,
            hits,
        }
    }

    fn accepted(&self) -> usize {
        self.accepted.load(Ordering::SeqCst)
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn hits(&self, path: &str) -> usize {
        *self.hits.lock().unwrap().get(path).unwrap_or(&0)
    }
}

fn serve_one(
    mut stream: TcpStream,
    hits: &Mutex<HashMap<String, usize>>,
    redirect_to: Option<String>,
    secret: Option<String>,
) {
    let mut buf = [0u8; 4096];
    let n = stream.read(&mut buf).unwrap_or(0);
    if n == 0 {
        return; // a speculative preconnect sends no request
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
    *hits.lock().unwrap().entry(path.clone()).or_default() += 1;
    let response = if path == "/redir" {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            redirect_to.unwrap_or_default()
        )
    } else {
        let (content_type, body) = body_for(&path, &secret.unwrap_or_default());
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    };
    let _ = stream.write_all(response.as_bytes());
}

fn body_for(path: &str, secret: &str) -> (&'static str, String) {
    match path {
        "/sub" => (
            "text/html",
            format!(
                "<title>Sub</title><img src='{secret}/pixel.png'><iframe src='{secret}/frame'></iframe><p id=ok>ok</p>"
            ),
        ),
        "/btn" => (
            "text/html",
            "<title>Btn</title><button id=b onclick=\"document.title='clicked'\">Go</button>"
                .to_string(),
        ),
        // A `rel=preconnect` hint is a connection Chrome makes on its own, with no page request.
        // Through an HTTP proxy only the `https` hint names its target (CONNECT): for the `http`
        // one Chrome opens a socket to the proxy and sends nothing until a request needs it.
        "/preconnect" => (
            "text/html",
            format!(
                "<title>Pre</title><link rel=preconnect href='{secret}/'><link rel=preconnect href='{}/'>",
                secret.replacen("http:", "https:", 1)
            ),
        ),
        "/worker-page" => (
            "text/html",
            "<title>Worker</title><script>new Worker('/worker.js')</script>".to_string(),
        ),
        "/shared-worker-page" => (
            "text/html",
            "<title>Shared</title><script>new SharedWorker('/worker.js')</script>".to_string(),
        ),
        "/worker.js" => (
            "text/javascript",
            format!("fetch('{secret}/from-worker').catch(() => {{}});"),
        ),
        "/ws-page" => (
            "text/html",
            format!(
                "<title>Ws</title><script>new WebSocket('{}/ws')</script>",
                secret.replacen("http:", "ws:", 1)
            ),
        ),
        _ => ("text/html", "<title>Home</title><p>home</p>".to_string()),
    }
}

/// Polls `cond` until it holds or ten seconds pass. The deadline only bounds the wait; a test
/// passes on the condition, never on the time spent.
async fn wait_until(mut cond: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        if cond() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

type Events = Arc<Mutex<Vec<BrowserEvent>>>;

fn recording(opts: LaunchOptions) -> (Events, LaunchOptions) {
    let events: Events = Arc::default();
    let sink = events.clone();
    let opts = opts.on_event(move |e| sink.lock().unwrap().push(e.clone()));
    (events, opts)
}

/// Denied events whose reason names `port`. [`policy_allowing`] writes the port into its reason.
fn denials_naming(events: &Events, port: u16) -> usize {
    let needle = format!("Some({port})");
    events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.kind == LifecycleKind::Denied && e.reason.contains(needle.as_str()))
        .count()
}

/// Allows exactly the listed `(host, port)` pairs and refuses every other request.
fn policy_allowing(targets: &[(&str, u16)]) -> NetworkPolicy {
    let targets: Vec<(String, u16)> = targets
        .iter()
        .map(|(host, port)| (host.to_string(), *port))
        .collect();
    NetworkPolicy::default().allow_with(move |r| {
        let listed = r
            .port
            .is_some_and(|port| targets.iter().any(|(h, p)| *p == port && *h == r.host));
        if listed {
            PolicyDecision::Allow
        } else {
            PolicyDecision::Deny(format!("not allowed: {}:{:?}", r.host, r.port))
        }
    })
}

fn pinned_to(s: &BrowserSession, port: u16) -> bool {
    s.pinned_connections().iter().any(|c| c.port == port)
}

fn pids_for(marker: &str) -> Vec<u32> {
    // One "<pid> <command line>" per process on both families.
    #[cfg(not(windows))]
    let out = Command::new("ps")
        .args(["-axo", "pid=,command="])
        .output()
        .unwrap();
    #[cfg(windows)]
    let out = Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "Get-CimInstance Win32_Process | ForEach-Object { [string]$_.ProcessId + ' ' + $_.CommandLine }",
        ])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.contains(marker))
        .filter_map(|l| l.split_whitespace().next()?.parse().ok())
        .collect()
}

async fn wait_gone(marker: &str) -> Vec<u32> {
    wait_until(|| pids_for(marker).is_empty()).await;
    pids_for(marker)
}

async fn wait_kind(events: &Events, kind: LifecycleKind) -> bool {
    wait_until(|| events.lock().unwrap().iter().any(|e| e.kind == kind)).await
}

/// Opens `page_path` on `page`, with `target` allowed or not, and waits until either the target
/// received a request or the browser refused its port. Returns the requests the target gained and
/// the refusals that name it.
async fn run_page(
    page: &Fixture,
    target: &Fixture,
    page_path: &str,
    target_path: &str,
    allow_target: bool,
) -> (usize, usize) {
    let mut allowed = vec![("127.0.0.1", page.port)];
    if allow_target {
        allowed.push(("127.0.0.1", target.port));
    }
    let (events, opts) = recording(LaunchOptions::default().network(policy_allowing(&allowed)));
    let s = BrowserSession::launch(opts).await.unwrap();
    let before = target.hits(target_path);
    let _p = s
        .new_page(&format!("{}{page_path}", page.base()))
        .await
        .unwrap();
    wait_until(|| target.hits(target_path) > before || denials_naming(&events, target.port) > 0)
        .await;
    let delivered = target.hits(target_path) - before;
    let refused = denials_naming(&events, target.port);
    s.shutdown().await;
    (delivered, refused)
}

/// Chrome's own connection to a `rel=preconnect` origin bypasses page interception, so the proxy
/// must refuse it alone. The same page with that origin allowed connects through the proxy.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    target_os = "macos",
    ignore = "Chrome uses the real login Keychain (rightkit#1306); run it with --ignored"
)]
async fn chrome_preconnect_to_a_denied_port_never_connects() {
    let _serial = SERIAL.lock().await;
    need_chrome!("chrome_preconnect_to_a_denied_port_never_connects");
    let hinted = Fixture::start(None, None);
    let page = Fixture::start(None, Some(hinted.base()));
    let page_url = format!("{}/preconnect", page.base());

    let (events, opts) =
        recording(LaunchOptions::default().network(policy_allowing(&[("127.0.0.1", page.port)])));
    let s = BrowserSession::launch(opts).await.unwrap();
    let _p = s.new_page(&page_url).await.unwrap();
    assert!(
        wait_until(|| denials_naming(&events, hinted.port) > 0).await,
        "the preconnect was never refused"
    );
    let connected = pinned_to(&s, hinted.port);
    s.shutdown().await;
    assert!(!connected, "the refused preconnect connected upstream");
    assert_eq!(hinted.accepted(), 0, "the refused port was connected to");

    let (events, opts) = recording(LaunchOptions::default().network(policy_allowing(&[
        ("127.0.0.1", page.port),
        ("127.0.0.1", hinted.port),
    ])));
    let s = BrowserSession::launch(opts).await.unwrap();
    let _p = s.new_page(&page_url).await.unwrap();
    let connected = wait_until(|| pinned_to(&s, hinted.port) && hinted.accepted() > 0).await;
    s.shutdown().await;
    assert!(connected, "the allowed preconnect never connected");
    assert_eq!(denials_naming(&events, hinted.port), 0);
}

/// A worker's fetch is not seen by page interception (dedicated and shared workers alike), so the
/// proxy must refuse it. The same page with the target allowed delivers exactly one request.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    target_os = "macos",
    ignore = "Chrome uses the real login Keychain (rightkit#1306); run it with --ignored"
)]
async fn worker_fetch_to_a_denied_port_is_refused_by_the_proxy() {
    let _serial = SERIAL.lock().await;
    need_chrome!("worker_fetch_to_a_denied_port_is_refused_by_the_proxy");
    let target = Fixture::start(None, None);
    let page = Fixture::start(None, Some(target.base()));
    for page_path in ["/worker-page", "/shared-worker-page"] {
        let (delivered, refused) = run_page(&page, &target, page_path, "/from-worker", false).await;
        assert!(
            refused > 0,
            "{page_path}: the worker's fetch was not refused"
        );
        assert_eq!(
            delivered, 0,
            "{page_path}: the refused fetch reached its server"
        );

        let (delivered, refused) = run_page(&page, &target, page_path, "/from-worker", true).await;
        assert_eq!(refused, 0, "{page_path}: the allowed fetch was refused");
        assert_eq!(
            delivered, 1,
            "{page_path}: the allowed fetch must arrive once"
        );
    }
}

/// A WebSocket handshake to a denied port never reaches its server; the allowed run delivers it.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    target_os = "macos",
    ignore = "Chrome uses the real login Keychain (rightkit#1306); run it with --ignored"
)]
async fn websocket_to_a_denied_port_is_refused_by_the_proxy() {
    let _serial = SERIAL.lock().await;
    need_chrome!("websocket_to_a_denied_port_is_refused_by_the_proxy");
    let target = Fixture::start(None, None);
    let page = Fixture::start(None, Some(target.base()));

    let (delivered, refused) = run_page(&page, &target, "/ws-page", "/ws", false).await;
    assert!(refused > 0, "the WebSocket handshake was not refused");
    assert_eq!(
        delivered, 0,
        "the refused WebSocket handshake reached its server"
    );

    let (delivered, refused) = run_page(&page, &target, "/ws-page", "/ws", true).await;
    assert_eq!(refused, 0, "the allowed WebSocket handshake was refused");
    assert_eq!(
        delivered, 1,
        "the allowed WebSocket handshake must arrive once"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    target_os = "macos",
    ignore = "Chrome uses the real login Keychain (rightkit#1306); run it with --ignored"
)]
async fn default_policy_blocks_before_any_request_and_callback_allows() {
    let _serial = SERIAL.lock().await;
    need_chrome!("default_policy_blocks_before_any_request_and_callback_allows");
    let fx = Fixture::start(None, None);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("page.html");
    std::fs::write(&file, "<title>File</title>").unwrap();
    let file_url = url::Url::from_file_path(&file).unwrap().to_string();

    let (events, opts) = recording(LaunchOptions::default());
    let s = BrowserSession::launch(opts).await.unwrap();
    // Loopback, localhost, the link-local metadata endpoint, a private range, IPv6 loopback, a
    // decimal IPv4 literal and file://. Each is refused before a request leaves.
    for url in [
        format!("{}/", fx.base()),
        format!("http://localhost:{}/", fx.port),
        "http://169.254.169.254/latest/meta-data".to_string(),
        "http://10.0.0.5/".to_string(),
        "http://[::1]/".to_string(),
        "http://2130706433/".to_string(), // decimal form of 127.0.0.1
        file_url.clone(),
    ] {
        let err = s
            .new_page(&url)
            .await
            .err()
            .unwrap_or_else(|| panic!("{url} was not denied"));
        assert!(matches!(err, BrowserError::Blocked(_)), "{url}: {err:?}");
    }
    assert_eq!(fx.hits("/"), 0, "a denied navigation reached the server");
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.kind == LifecycleKind::Denied)
            .count()
            >= 7
    );
    s.shutdown().await;

    // The same server, allowed by the per-request callback, serves the page.
    let s = BrowserSession::launch(
        LaunchOptions::default().network(policy_allowing(&[("127.0.0.1", fx.port)])),
    )
    .await
    .unwrap();
    let p = s.new_page(&format!("{}/", fx.base())).await.unwrap();
    assert_eq!(p.title().await, "Home");
    assert_eq!(fx.hits("/"), 1);
    s.shutdown().await;

    // The file scheme opens only when a policy allows it.
    let s = BrowserSession::launch(
        LaunchOptions::default().network(NetworkPolicy::default().allow_scheme("file")),
    )
    .await
    .unwrap();
    let p = s.new_page(&file_url).await.unwrap();
    assert_eq!(p.title().await, "File");
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    target_os = "macos",
    ignore = "Chrome uses the real login Keychain (rightkit#1306); run it with --ignored"
)]
async fn redirects_and_subresources_are_blocked_in_the_browser() {
    let _serial = SERIAL.lock().await;
    need_chrome!("redirects_and_subresources_are_blocked_in_the_browser");
    // `secret` is a loopback service the policy refuses unless a test lists its port.
    let secret = Fixture::start(None, None);
    let allowed = Fixture::start(
        Some(format!("{}/redir-target", secret.base())),
        Some(secret.base()),
    );

    {
        let (events, opts) = recording(
            LaunchOptions::default().network(policy_allowing(&[("127.0.0.1", allowed.port)])),
        );
        let s = BrowserSession::launch(opts).await.unwrap();
        // A redirect hop to the refused service is stopped in the browser.
        let _ = s.new_page(&format!("{}/redir", allowed.base())).await;
        assert!(
            wait_until(|| denials_naming(&events, secret.port) > 0).await,
            "the redirect hop was not refused"
        );
        assert_eq!(allowed.hits("/redir"), 1);
        assert_eq!(
            secret.hits("/redir-target"),
            0,
            "redirect target reached the refused service"
        );

        // An image and a cross-site iframe pointing at the refused service: the page loads, both
        // are refused.
        let p = s
            .new_page(&format!("{}/sub", allowed.base()))
            .await
            .unwrap();
        assert_eq!(p.title().await, "Sub");
        assert!(
            wait_until(|| {
                let blocked = p.blocked_requests();
                blocked.iter().any(|b| b.url.ends_with("/pixel.png"))
                    && blocked.iter().any(|b| b.url.ends_with("/frame"))
            })
            .await,
            "{:?}",
            p.blocked_requests()
        );
        assert_eq!(secret.hits("/pixel.png"), 0);
        assert_eq!(secret.hits("/frame"), 0);

        // A script fetch is refused too. Its promise settles only after the browser has decided,
        // so a request that reached the server would already be counted.
        let outcome = p
            .eval(&format!(
                "fetch('{}/xhr').then(() => 'reached').catch(() => 'blocked')",
                secret.base()
            ))
            .await
            .unwrap();
        assert_eq!(outcome, "blocked");
        assert_eq!(secret.hits("/xhr"), 0);
        s.shutdown().await;
    }

    // Control: the same servers and pages with the refused service's port listed too.
    {
        let (_events, opts) = recording(LaunchOptions::default().network(policy_allowing(&[
            ("127.0.0.1", allowed.port),
            ("127.0.0.1", secret.port),
        ])));
        let s = BrowserSession::launch(opts).await.unwrap();
        let redirect_before = secret.hits("/redir-target");
        let p = s
            .new_page(&format!("{}/redir", allowed.base()))
            .await
            .unwrap();
        assert_eq!(p.title().await, "Home");
        assert_eq!(secret.hits("/redir-target") - redirect_before, 1);

        let (pixel_before, frame_before) = (secret.hits("/pixel.png"), secret.hits("/frame"));
        let sub = s
            .new_page(&format!("{}/sub", allowed.base()))
            .await
            .unwrap();
        assert!(
            wait_until(|| {
                secret.hits("/pixel.png") > pixel_before && secret.hits("/frame") > frame_before
            })
            .await,
            "the allowed subresources never arrived"
        );
        assert_eq!(secret.hits("/pixel.png") - pixel_before, 1);
        assert_eq!(secret.hits("/frame") - frame_before, 1);

        // The script fetch settles whether or not CORS passes it, so its request is counted by now.
        sub.eval(&format!(
            "fetch('{}/xhr').then(() => 'reached').catch(() => 'blocked')",
            secret.base()
        ))
        .await
        .unwrap();
        assert_eq!(
            secret.hits("/xhr"),
            1,
            "the allowed script fetch never arrived"
        );
        s.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    target_os = "macos",
    ignore = "Chrome uses the real login Keychain (rightkit#1306); run it with --ignored"
)]
async fn admission_denies_before_side_effect_and_sees_typed_requests() {
    let _serial = SERIAL.lock().await;
    need_chrome!("admission_denies_before_side_effect_and_sees_typed_requests");
    let fx = Fixture::start(None, None);
    // (action, url, target) for every admission request.
    type Seen = Arc<Mutex<Vec<(ActionKind, Option<String>, Option<String>)>>>;
    let seen: Seen = Arc::default();
    let clicks_open = Arc::new(AtomicBool::new(false));
    let navigation_open = Arc::new(AtomicBool::new(true));
    let (log, clicks, navs) = (seen.clone(), clicks_open.clone(), navigation_open.clone());
    let hook: AdmissionHook = Arc::new(move |req| {
        let (log, clicks, navs) = (log.clone(), clicks.clone(), navs.clone());
        Box::pin(async move {
            log.lock()
                .unwrap()
                .push((req.action, req.url.clone(), req.target.clone()));
            let open = match req.action {
                ActionKind::Click => clicks.load(Ordering::SeqCst),
                ActionKind::Navigate => navs.load(Ordering::SeqCst),
                _ => true,
            };
            if open {
                Decision::Allow
            } else {
                Decision::Deny("needs approval".into())
            }
        })
    });
    let s = BrowserSession::launch(
        LaunchOptions::default()
            .network(NetworkPolicy::default().allow_host("127.0.0.1"))
            .admission(hook),
    )
    .await
    .unwrap();
    let p = s.new_page(&format!("{}/btn", fx.base())).await.unwrap();

    // A denied click does not happen.
    let err = p.click(&Target::css("#b")).await.unwrap_err();
    assert!(
        matches!(&err, BrowserError::Denied(m) if m.contains("approval")),
        "{err:?}"
    );
    assert_eq!(
        p.title().await,
        "Btn",
        "denied click must not have happened"
    );

    // The same click happens once the hook allows clicks.
    clicks_open.store(true, Ordering::SeqCst);
    p.click(&Target::css("#b")).await.unwrap();
    p.wait_eval("document.title==='clicked'", Duration::from_secs(5))
        .await
        .unwrap();

    // An allowed action is reported with its typed fields.
    p.hover(&Target::css("#b")).await.unwrap();
    {
        let seen = seen.lock().unwrap();
        assert!(seen.iter().any(|(a, u, _)| *a == ActionKind::Navigate
            && u.as_deref().is_some_and(|u| u.ends_with("/btn"))));
        assert!(seen
            .iter()
            .any(|(a, _, t)| *a == ActionKind::Click && t.as_deref() == Some("css:#b")));
    }

    // A denied navigation never reaches the server; the allowed one does.
    navigation_open.store(false, Ordering::SeqCst);
    assert!(matches!(
        s.new_page(&format!("{}/never", fx.base())).await,
        Err(BrowserError::Denied(_))
    ));
    assert_eq!(fx.hits("/never"), 0);
    navigation_open.store(true, Ordering::SeqCst);
    s.new_page(&format!("{}/never", fx.base())).await.unwrap();
    assert_eq!(fx.hits("/never"), 1);
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    target_os = "macos",
    ignore = "Chrome uses the real login Keychain (rightkit#1306); run it with --ignored"
)]
async fn profiles_are_isolated_and_caller_flags_are_refused() {
    let _serial = SERIAL.lock().await;
    need_chrome!("profiles_are_isolated_and_caller_flags_are_refused");
    let fx = Fixture::start(None, None);
    let allow_fixture =
        || LaunchOptions::default().network(policy_allowing(&[("127.0.0.1", fx.port)]));

    // Ephemeral by default: state does not survive, and the directory is removed.
    let s1 = BrowserSession::launch(allow_fixture()).await.unwrap();
    let dir = s1.profile_dir().to_path_buf();
    let p = s1.new_page(&format!("{}/", fx.base())).await.unwrap();
    p.eval("localStorage.setItem('k','v'); 1").await.unwrap();
    s1.shutdown().await;
    drop(s1);
    assert!(!dir.exists(), "temporary profile must be deleted");
    let s2 = BrowserSession::launch(allow_fixture()).await.unwrap();
    let p = s2.new_page(&format!("{}/", fx.base())).await.unwrap();
    assert_eq!(
        p.eval("localStorage.getItem('k')").await.unwrap(),
        serde_json::Value::Null
    );
    s2.shutdown().await;

    // The caller cannot pass in another profile or a debugging endpoint.
    let elsewhere = tempfile::tempdir().unwrap();
    let flags = [
        format!("--user-data-dir={}", elsewhere.path().display()),
        "remote-debugging-port=9222".to_string(),
        "--profile-directory=Default".to_string(),
    ];
    for flag in flags {
        let mut opts = allow_fixture();
        opts.extra_args = vec![flag.clone()];
        assert!(
            matches!(
                BrowserSession::launch(opts).await,
                Err(BrowserError::Invalid(_))
            ),
            "{flag}"
        );
    }

    // Control: the same options without the refused flags launch and load.
    let s3 = BrowserSession::launch(allow_fixture()).await.unwrap();
    let p = s3.new_page(&format!("{}/", fx.base())).await.unwrap();
    assert_eq!(p.title().await, "Home");
    s3.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    target_os = "macos",
    ignore = "Chrome uses the real login Keychain (rightkit#1306); run it with --ignored"
)]
async fn chromium_child_is_owned_and_dies_on_shutdown_cancel_and_drop() {
    let _serial = SERIAL.lock().await;
    need_chrome!("chromium_child_is_owned_and_dies_on_shutdown_cancel_and_drop");
    // Graceful shutdown.
    let s = BrowserSession::launch(LaunchOptions::default())
        .await
        .unwrap();
    let marker = s.profile_dir().to_string_lossy().to_string();
    let pid = s.process_id().expect("owned child pid");
    assert!(pids_for(&marker).contains(&pid));
    s.shutdown().await;
    assert!(
        wait_gone(&marker).await.is_empty(),
        "chrome processes survived shutdown"
    );
    drop(s);

    // Cancel kills immediately, helpers included.
    let s = BrowserSession::launch(LaunchOptions::default())
        .await
        .unwrap();
    let marker = s.profile_dir().to_string_lossy().to_string();
    let _p = s.new_page("about:blank").await.unwrap();
    assert!(!pids_for(&marker).is_empty());
    s.cancel().await;
    assert!(
        wait_gone(&marker).await.is_empty(),
        "chrome processes survived cancel"
    );
    drop(s);

    // A session dropped without shutdown leaves nothing behind.
    let s = BrowserSession::launch(LaunchOptions::default())
        .await
        .unwrap();
    let marker = s.profile_dir().to_string_lossy().to_string();
    let p = s.new_page("about:blank").await.unwrap();
    assert!(!pids_for(&marker).is_empty());
    drop(p);
    drop(s);
    assert!(
        wait_gone(&marker).await.is_empty(),
        "chrome processes survived drop"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    target_os = "macos",
    ignore = "Chrome uses the real login Keychain (rightkit#1306); run it with --ignored"
)]
async fn lifecycle_start_stop_and_crash_events_carry_session_reason_and_time() {
    let _serial = SERIAL.lock().await;
    need_chrome!("lifecycle_start_stop_and_crash_events_carry_session_reason_and_time");
    // Start, then a graceful stop: exactly one of each, no crash.
    let (events, opts) = recording(LaunchOptions::default());
    let s = BrowserSession::launch(opts).await.unwrap();
    let sid = s.id().to_string();
    s.shutdown().await;
    s.shutdown().await;
    drop(s);
    {
        let ev = events.lock().unwrap();
        let kinds: Vec<_> = ev.iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            vec![LifecycleKind::Start, LifecycleKind::Stop],
            "{ev:?}"
        );
        for e in ev.iter() {
            assert_eq!(e.session_id, sid);
            assert!(!e.reason.is_empty());
            assert!(e.timestamp_ms() > 0);
            assert!(e.pid.is_some());
        }
        assert_eq!(ev[1].reason, "shutdown");
    }

    // Chrome killed from outside: a crash event, then a stop on cleanup.
    let (events, opts) = recording(LaunchOptions::default());
    let s = BrowserSession::launch(opts).await.unwrap();
    let pid = s.process_id().unwrap().to_string();
    #[cfg(unix)]
    let _ = Command::new("kill").args(["-9", &pid]).status();
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid])
        .status();
    assert!(
        wait_kind(&events, LifecycleKind::Crash).await,
        "no crash event"
    );
    s.shutdown().await;
    {
        let ev = events.lock().unwrap();
        let crash = ev.iter().find(|e| e.kind == LifecycleKind::Crash).unwrap();
        assert_eq!(crash.session_id, s.id());
        assert!(
            crash.reason.contains("exited") || crash.reason.contains("lost"),
            "{crash:?}"
        );
        assert_eq!(ev.last().unwrap().kind, LifecycleKind::Stop);
        assert_eq!(
            ev.iter().filter(|e| e.kind == LifecycleKind::Crash).count(),
            1
        );
    }

    // Renderer crash on one page: a page-scoped crash event.
    let (events, opts) = recording(LaunchOptions::default().network(NetworkPolicy::unrestricted()));
    let s = BrowserSession::launch(opts).await.unwrap();
    let p = s.new_page("about:blank").await.unwrap();
    let went = tokio::time::timeout(Duration::from_secs(5), p.goto("chrome://crash")).await;
    if !wait_kind(&events, LifecycleKind::Crash).await {
        // Late or never: give it a minute more, then say what the page and Chrome's processes do.
        // Nothing here holds the lock across the panic: the session's last event is recorded in it.
        let since = Instant::now();
        let mut late = None;
        while late.is_none() && since.elapsed() < Duration::from_secs(60) {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let seen = events
                .lock()
                .unwrap()
                .iter()
                .any(|e| e.kind == LifecycleKind::Crash);
            late = seen.then(|| since.elapsed());
        }
        let answers = tokio::time::timeout(Duration::from_secs(5), p.eval("1+1")).await;
        let listed = Command::new("ps")
            .args(["-eo", "pid,ppid,stat,wchan:32,args"])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
            .unwrap_or_default();
        let chrome: Vec<String> = listed
            .lines()
            .filter(|line| line.contains("--type=") || line.contains("crashpad"))
            .map(|line| line.chars().take(200).collect())
            .collect();
        let seen = events.lock().unwrap().clone();
        panic!(
            "no renderer crash event in 10 s; after a further wait: {late:?}; goto said {went:?}; the page then said {answers:?}; events {seen:?}; processes:\n{}",
            chrome.join("\n")
        );
    }
    {
        let ev = events.lock().unwrap();
        let crash = ev.iter().find(|e| e.kind == LifecycleKind::Crash).unwrap();
        assert_eq!(crash.page_id.as_deref(), Some(p.id()));
        assert_eq!(crash.reason, "renderer crashed");
    }
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    target_os = "macos",
    ignore = "Chrome uses the real login Keychain (rightkit#1306); run it with --ignored"
)]
async fn new_tab_and_denied_events_are_typed() {
    let _serial = SERIAL.lock().await;
    need_chrome!("new_tab_and_denied_events_are_typed");
    let fx = Fixture::start(None, None);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("page.html");
    std::fs::write(&file, "<title>File</title>").unwrap();
    let file_url = url::Url::from_file_path(&file).unwrap().to_string();

    let (events, opts) = recording(LaunchOptions::default());
    let s = BrowserSession::launch(opts).await.unwrap();
    match s
        .new_page("http://169.254.169.254/latest/meta-data/")
        .await
        .err()
        .unwrap()
    {
        BrowserError::Blocked(d) => {
            assert_eq!(d.resource_type, "Navigation");
            assert!(
                matches!(
                    d.reason,
                    BlockReason::Address {
                        class: AddressClass::LinkLocal,
                        ..
                    }
                ),
                "{:?}",
                d.reason
            );
        }
        other => panic!("{other:?}"),
    }
    let err = s.new_page(&file_url).await.err().unwrap();
    assert!(
        matches!(err, BrowserError::Blocked(ref d) if matches!(d.reason, BlockReason::Scheme(_)))
    );
    {
        let ev = events.lock().unwrap();
        let denied: Vec<_> = ev
            .iter()
            .filter(|e| e.kind == LifecycleKind::Denied)
            .collect();
        assert_eq!(denied.len(), 2, "{ev:?}");
        for e in denied {
            assert_eq!(e.session_id, s.id());
            assert!(e.blocked.is_some());
            assert_eq!(e.what.as_deref(), Some("Navigation"));
        }
    }
    s.shutdown().await;

    // Control: the same path to an allowed loopback page opens and records no denial.
    let (events, opts) = recording(
        LaunchOptions::default().network(NetworkPolicy::default().allow_host("127.0.0.1")),
    );
    let s = BrowserSession::launch(opts).await.unwrap();
    let p = s.new_page(&format!("{}/", fx.base())).await.unwrap();
    assert_eq!(p.title().await, "Home");
    assert!(!events
        .lock()
        .unwrap()
        .iter()
        .any(|e| e.kind == LifecycleKind::Denied));
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    target_os = "macos",
    ignore = "Chrome uses the real login Keychain (rightkit#1306); run it with --ignored"
)]
async fn cross_site_iframe_and_subresources_are_intercepted() {
    let _serial = SERIAL.lock().await;
    need_chrome!("cross_site_iframe_and_subresources_are_intercepted");
    // `localhost` and `127.0.0.1` are different sites, so the iframe is genuinely cross-site.
    let other = Fixture::start(None, None);
    let other_origin = format!("http://localhost:{}", other.port);
    let page = Fixture::start(None, Some(other_origin.clone()));

    // Refused: only the top-level fixture is listed.
    {
        let (_events, opts) = recording(
            LaunchOptions::default().network(policy_allowing(&[("127.0.0.1", page.port)])),
        );
        let s = BrowserSession::launch(opts).await.unwrap();
        let p = s.new_page(&format!("{}/sub", page.base())).await.unwrap();
        assert!(
            wait_until(|| {
                let blocked = p.blocked_requests();
                blocked
                    .iter()
                    .any(|b| b.url == format!("{other_origin}/frame"))
                    && blocked
                        .iter()
                        .any(|b| b.url == format!("{other_origin}/pixel.png"))
            })
            .await,
            "{:?}",
            p.blocked_requests()
        );
        assert_eq!(
            other.hits("/frame"),
            0,
            "cross-site iframe request reached the refused origin"
        );
        assert_eq!(other.hits("/pixel.png"), 0);
        s.shutdown().await;
    }

    // Allowed: the same page with the other origin listed. The iframe loads and is cross-origin.
    let (_events, opts) = recording(LaunchOptions::default().network(policy_allowing(&[
        ("127.0.0.1", page.port),
        ("localhost", other.port),
    ])));
    let s = BrowserSession::launch(opts).await.unwrap();
    let p = s.new_page(&format!("{}/sub", page.base())).await.unwrap();
    p.wait_eval("window.frames.length===1", Duration::from_secs(5))
        .await
        .unwrap();
    assert!(
        wait_until(|| other.hits("/frame") > 0).await,
        "the allowed iframe never arrived"
    );
    assert_eq!(other.hits("/frame"), 1);
    let kind = p
        .eval(
            "(()=>{try{frames[0].document;return 'same-origin'}catch(e){return 'cross-origin'}})()",
        )
        .await
        .unwrap();
    assert_eq!(kind, "cross-origin");
    assert!(s
        .pinned_connections()
        .iter()
        .any(|c| c.host == "localhost" && c.port == other.port));
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    target_os = "macos",
    ignore = "Chrome uses the real login Keychain (rightkit#1306); run it with --ignored"
)]
async fn dns_answer_is_resolved_once_and_pinned() {
    let _serial = SERIAL.lock().await;
    need_chrome!("dns_answer_is_resolved_once_and_pinned");
    let fx = Fixture::start(None, None);
    let port = fx.port;

    // Refused: a name that resolves to loopback is refused unless the policy lists it.
    {
        let policy = NetworkPolicy::default().with_resolver(|host| {
            if host == "rebind.example" {
                vec!["127.0.0.1".parse().unwrap()]
            } else {
                Vec::new()
            }
        });
        let s = BrowserSession::launch(LaunchOptions::default().network(policy))
            .await
            .unwrap();
        let err = s
            .new_page(&format!("http://rebind.example:{port}/rebind"))
            .await
            .err()
            .unwrap();
        assert!(
            matches!(&err, BrowserError::Blocked(d)
                if matches!(d.reason, BlockReason::Address { class: AddressClass::Loopback, .. })),
            "{err:?}"
        );
        assert_eq!(fx.hits("/rebind"), 0, "refused loopback name was reached");
        assert!(s.pinned_connections().is_empty());
        s.shutdown().await;
    }

    // Allowed, resolved once: the first answer is loopback and every later answer is a private
    // address. A later answer would be refused, so reaching the server shows the first was used.
    let calls = Arc::new(Mutex::new(0usize));
    let counter = calls.clone();
    let policy = NetworkPolicy::default()
        .allow_with(move |r| {
            if r.host == "rebind.example" && r.port == Some(port) {
                PolicyDecision::Allow
            } else {
                PolicyDecision::Default
            }
        })
        .with_resolver(move |host| {
            if host == "intranet.example" {
                return vec!["10.1.2.3".parse().unwrap()];
            }
            if host != "rebind.example" {
                return Vec::new();
            }
            let mut n = counter.lock().unwrap();
            *n += 1;
            if *n == 1 {
                vec!["127.0.0.1".parse().unwrap()]
            } else {
                vec!["10.1.2.3".parse().unwrap()]
            }
        });
    let s = BrowserSession::launch(LaunchOptions::default().network(policy))
        .await
        .unwrap();
    let _p = s
        .new_page(&format!("http://rebind.example:{port}/rebind"))
        .await
        .unwrap();
    assert_eq!(fx.hits("/rebind"), 1);
    let _q = s
        .new_page(&format!("http://rebind.example:{port}/again"))
        .await
        .unwrap();
    assert_eq!(fx.hits("/again"), 1);
    assert_eq!(*calls.lock().unwrap(), 1, "name must be resolved once");
    let conns = s.pinned_connections();
    assert!(
        !conns.is_empty() && conns.iter().all(|c| c.ip.to_string() == "127.0.0.1"),
        "{conns:?}"
    );

    // A name that resolves to a private address is refused outright, with no connection.
    let err = s.new_page("http://intranet.example/").await.err().unwrap();
    assert!(
        matches!(&err, BrowserError::Blocked(d)
            if matches!(d.reason, BlockReason::Address { class: AddressClass::Private, .. })),
        "{err:?}"
    );
    assert!(s
        .pinned_connections()
        .iter()
        .all(|c| c.host != "intranet.example"));
    s.shutdown().await;
}

/// Chromium joins the caller's job object and dies when the caller closes it, with no breakaway.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn chromium_joins_the_callers_job_and_dies_when_the_caller_closes_it() {
    let _serial = SERIAL.lock().await;
    need_chrome!("chromium_joins_the_callers_job_and_dies_when_the_caller_closes_it");
    use std::ffi::c_void;
    use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(
            job: *mut c_void,
            class: u32,
            info: *const c_void,
            len: u32,
        ) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn IsProcessInJob(process: *mut c_void, job: *mut c_void, result: *mut i32) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    // JOBOBJECT_EXTENDED_LIMIT_INFORMATION (144 bytes on x64); LimitFlags sits at byte 16.
    let job = unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        assert!(!raw.is_null());
        let mut info = [0u64; 18];
        info[2] = 0x2000; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        assert_ne!(
            SetInformationJobObject(raw, 9, info.as_ptr().cast(), 144),
            0
        );
        OwnedHandle::from_raw_handle(raw)
    };
    let in_job = |pid: u32| unsafe {
        let process = OpenProcess(0x1000, 0, pid);
        if process.is_null() {
            return None; // already gone
        }
        let mut inside = 0;
        IsProcessInJob(process, job.as_raw_handle(), &mut inside);
        CloseHandle(process);
        Some(inside != 0)
    };

    let s = BrowserSession::launch(
        LaunchOptions::default()
            .windows_job(job.as_handle())
            .unwrap(),
    )
    .await
    .unwrap();
    let marker = s.profile_dir().to_string_lossy().to_string();
    let p = s.new_page("about:blank").await.unwrap();
    let pids = pids_for(&marker);
    assert!(pids.len() >= 2, "browser plus helpers expected: {pids:?}");
    for pid in &pids {
        assert_ne!(
            in_job(*pid),
            Some(false),
            "chromium process {pid} is outside the caller's job"
        );
    }

    // The caller closes its job while the session is still alive: everything dies.
    drop(job);
    assert!(
        wait_gone(&marker).await.is_empty(),
        "chromium survived the caller closing its job"
    );
    drop(p);
    drop(s);
}
