//! A hostile page in a real view: it asks for device permissions, opens a popup that leaves the allow-list, then leaves it
//! itself. A second view is parked and brought back: on Windows its timers stop, and it is the same document after.
//! Everything is served from this machine: 127.0.0.1 is the allowed site, localhost the outside one.
//! No test harness, because macOS wants the event loop on the main thread. It opens windows, so it does nothing until it is
//! asked with `--run`, on a desktop where a window disturbs nobody.
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_content_views::{
    Color, ContentViews, OriginPolicy, ProfileSlot, Rect, Url, ViewBackground, ViewHooks, ViewSpec,
    ViewsConfig, store_id,
};
use tauri::Manager;

type Log = Arc<Mutex<Vec<String>>>;

fn add(log: &Log, line: String) {
    log.lock().unwrap_or_else(|p| p.into_inner()).push(line);
}

fn lines(log: &Log) -> Vec<String> {
    log.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// The page asks, reports through its title, then tries to leave.
fn hostile(port: u16) -> String {
    format!(
        "<title>start</title><script>(async () => {{
          let ask = (p) => Promise.race([p, new Promise((r) => setTimeout(() => r('no answer'), 4000))]);
          let notes = window.Notification ? await ask(Notification.requestPermission()) : 'absent';
          let mic = 'absent';
          if (navigator.mediaDevices) mic = await ask(navigator.mediaDevices.getUserMedia({{audio: true}}).then(() => 'granted', (e) => e.name));
          document.title = 'asked notes=' + notes + ' mic=' + mic;
          window.open('/bounce', 'w', 'width=300,height=200');
          if (navigator.userAgent.includes('Windows')) window.open('/selfclose', 's', 'width=200,height=200');
          setTimeout(() => {{ location.href = 'http://localhost:{port}/out-page'; }}, 2500);
        }})()</script>"
    )
}

/// Declares no background, and counts in its title under a name made once per document.
const STAY: &str = "<title>stay</title><p>text</p><script>let n = 0, id = Math.random();
setInterval(() => { document.title = 'stay ' + id + ' ' + (++n); }, 200);</script>";

/// The document's name and count, from the newest title `STAY` set.
fn stayed(titles: &[String]) -> Option<(String, u32)> {
    titles.iter().rev().find_map(|title| {
        let (name, count) = title.strip_prefix("stay ")?.split_once(' ')?;
        Some((name.to_owned(), count.parse().ok()?))
    })
}

fn answer(mut stream: TcpStream, port: u16, asked: &Log) -> std::io::Result<()> {
    let mut first = String::new();
    BufReader::new(stream.try_clone()?).read_line(&mut first)?;
    let path = first.split(' ').nth(1).unwrap_or("").to_owned();
    add(asked, path.clone());
    let (status, body) = match path.as_str() {
        "/" => ("200 OK", hostile(port)),
        "/stay" => ("200 OK", STAY.into()),
        "/selfclose" => ("200 OK", "<script>window.close()</script>".into()),
        "/bounce" | "/redirecting" => ("302 Found", String::new()),
        _ => ("200 OK", "<title>OUTSIDE</title>".into()),
    };
    let outside = if path == "/redirecting" {
        "out-start"
    } else {
        "out-popup"
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nLocation: http://localhost:{port}/{outside}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if !std::env::args().any(|arg| arg == "--run") {
        println!("not run: it opens windows; pass --run");
        return Ok(());
    }
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    let (asked, refused, titles) = (Log::default(), Log::default(), Log::default());
    let closed = Log::default();
    let server_log = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if let Err(error) = answer(stream, port, &server_log) {
                eprintln!("serve: {error}");
            }
        }
    });

    let (refusing, refusals) = std::sync::mpsc::channel::<String>();
    let (off, seen) = (refused.clone(), titles.clone());
    let (gone, said_closed) = (closed.clone(), closed.clone());
    let profile = std::env::temp_dir().join(format!("content-views-guard-{}", std::process::id()));
    let redirecting = profile.with_extension("redirecting");
    let staying = profile.with_extension("staying");
    let app = tauri::Builder::default()
        .setup(move |app| {
            tauri::window::WindowBuilder::new(app, "main")
                .inner_size(800.0, 600.0)
                .visible(false)
                .build()?;
            let views = ContentViews::new(
                app.handle().clone(),
                ViewsConfig {
                    parent: "main".into(),
                    prefix: "svc-".into(),
                    popup_prefix: "popup-".into(),
                    max_popups: 3,
                },
                ViewHooks {
                    on_off_list: Arc::new(move |key, url, view_closed| {
                        if view_closed {
                            add(&gone, key.to_owned());
                        }
                        add(&off, url.path().to_owned());
                        if refusing.send(url.path().to_owned()).is_err() {
                            eprintln!("refused after the end: {url}");
                        }
                    }),
                    on_title: Arc::new(move |_, title| add(&seen, title)),
                    ..ViewHooks::default()
                },
            );
            let whole = Rect {
                x: 0.0,
                y: 0.0,
                width: 800.0,
                height: 600.0,
            };
            views.create(
                ViewSpec {
                    key: "a".into(),
                    url: Url::parse(&format!("http://127.0.0.1:{port}/"))?,
                    profile: ProfileSlot {
                        data_dir: profile,
                        store_id: store_id("guard-test"),
                    },
                    allow: Arc::new(|url| url.host_str() == Some("127.0.0.1")),
                    policy: OriginPolicy::Enforce,
                    user_agent: None,
                    popup_title: "popup".into(),
                    background: None,
                },
                whole,
            )?;
            views.create(
                ViewSpec {
                    key: "b".into(),
                    url: Url::parse(&format!("http://127.0.0.1:{port}/redirecting"))?,
                    profile: ProfileSlot {
                        data_dir: redirecting,
                        store_id: store_id("guard-redirect"),
                    },
                    allow: Arc::new(|url| url.host_str() == Some("127.0.0.1")),
                    policy: OriginPolicy::Enforce,
                    user_agent: None,
                    popup_title: "popup".into(),
                    background: None,
                },
                whole,
            )?;
            views.create(
                ViewSpec {
                    key: "c".into(),
                    url: Url::parse(&format!("http://127.0.0.1:{port}/stay"))?,
                    profile: ProfileSlot {
                        data_dir: staying,
                        store_id: store_id("guard-stay"),
                    },
                    allow: Arc::new(|url| url.host_str() == Some("127.0.0.1")),
                    policy: OriginPolicy::Enforce,
                    user_agent: None,
                    popup_title: "popup".into(),
                    background: Some(ViewBackground {
                        light: Color(255, 255, 255, 255),
                        dark: Color(10, 9, 8, 255),
                    }),
                },
                whole,
            )?;
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                // Up to the page leaving, then until nothing more happens (its popup closes, the last page returns).
                while let Ok(path) = refusals.recv_timeout(Duration::from_secs(30)) {
                    if path == "/out-page" {
                        break;
                    }
                }
                while refusals.recv_timeout(Duration::from_secs(4)).is_ok() {}
                let wait = || std::thread::sleep(Duration::from_secs(2));
                let suspended = views.suspend("c");
                wait();
                let parked = stayed(&lines(&titles));
                wait();
                let still = stayed(&lines(&titles));
                let shown = views.show("c", whole, None);
                wait();
                let back = stayed(&lines(&titles));
                let popups = handle
                    .webview_windows()
                    .keys()
                    .filter(|label| label.starts_with("popup-"))
                    .count();
                let at = views
                    .current_url("a")
                    .map(|url| url.to_string())
                    .unwrap_or_default();
                let (asked, refused, titles) = (lines(&asked), lines(&refused), lines(&titles));
                println!("asked {asked:?}\nrefused {refused:?}\ntitles {titles:?}\nat {at}\npopups {popups}");
                let answered = titles.iter().find(|title| title.starts_with("asked"));
                let says = |what: &str| answered.is_some_and(|title| title.contains(what));
                let mac = cfg!(target_os = "macos");
                let checks = [
                    (
                        "a start page that redirects away is refused once",
                        refused.iter().filter(|p| *p == "/out-start").count() == 1,
                    ),
                    ("its view is closed on macOS", !mac || !views.exists("b")),
                    (
                        "and is reported closed",
                        !mac || lines(&said_closed).iter().any(|key| key == "b"),
                    ),
                    ("the page asked", answered.is_some()),
                    ("nothing was granted", !says("granted")),
                    ("nothing was left waiting", !says("no answer")),
                    ("leaving was refused", refused.iter().any(|p| p == "/out-page")),
                    // macOS closes a view whose page left; Windows stops it from leaving.
                    (
                        "the view is closed or still on the allowed site",
                        if mac {
                            !views.exists("a")
                        } else {
                            at.starts_with("http://127.0.0.1")
                        },
                    ),
                    // It can only be gone by closing its window: the page itself asks to close.
                    (
                        "a popup closed itself",
                        mac || asked.iter().any(|p| p == "/selfclose"),
                    ),
                    ("no popup stayed open", popups == 0),
                    (
                        "a suspended view runs no timers",
                        !cfg!(windows) || (suspended.is_ok() && still.is_some() && parked == still),
                    ),
                    (
                        "and comes back as the same document",
                        shown.is_ok()
                            && matches!((&still, &back), (Some(a), Some(b)) if a.0 == b.0 && b.1 > a.1),
                    ),
                    (
                        "which was loaded once",
                        asked.iter().filter(|p| *p == "/stay").count() == 1,
                    ),
                    // Windows may send the request before it refuses, and drops it; macOS closes the view once the page has arrived.
                    (
                        "the outside page was never shown",
                        mac || !titles.iter().any(|title| title == "OUTSIDE"),
                    ),
                    (
                        "the popup was refused outside",
                        mac || refused.iter().any(|p| p == "/out-popup"),
                    ),
                ];
                let mut failed = 0;
                for (what, held) in checks {
                    println!("{} {what}", if held { "pass" } else { "FAIL" });
                    failed += i32::from(!held);
                }
                handle.exit(failed);
            });
            Ok(())
        })
        .build(tauri::test::mock_context(tauri::test::noop_assets()))?;
    #[cfg(target_os = "macos")]
    let app = {
        let mut app = app;
        app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
        app
    };
    app.run(|_, _| {});
    Ok(())
}
