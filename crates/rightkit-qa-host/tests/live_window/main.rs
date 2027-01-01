//! Pointer and key orders against a real WKWebView (rightkit#2968). The window is hidden and the app never takes the
//! focus. Two tests hold the page or the main thread for 12 s, longer than an order may take.
#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    mac::main()
}

#[cfg(target_os = "macos")]
mod mac {
    use rightkit_qa_host::live::{
        eval, mute_tooltips, order, tooltip_panel_shows, tooltip_state, tooltips_shown, Page,
    };
    use serde_json::{json, Value};
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::time::{Duration, Instant};
    use tauri::test::{mock_context, noop_assets};
    use tauri::webview::WebviewBuilder;
    use tauri::{LogicalPosition, LogicalSize, Manager, WebviewUrl, WebviewWindowBuilder, Wry};

    #[repr(C)]
    struct Point(f64, f64);
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGWarpMouseCursorPosition(to: Point) -> i32;
    }

    type Win = Page<Wry>;
    const NAMES: [&str; 13] = [
        "a_hidden_session_shows_no_tooltip",
        "keys_reach_the_page_by_name",
        "keys_edit_a_text_field",
        "an_edit_chord_reaches_the_page_first_and_then_edits",
        "an_edit_chord_reaches_the_frame_that_holds_the_caret",
        "a_click_is_confirmed_and_seen_once",
        "a_click_still_counts_while_the_page_is_read",
        "a_click_the_page_hides_is_unconfirmed",
        "a_click_that_navigates_is_unconfirmed_and_the_next_page_takes_orders",
        "a_slow_page_after_the_click_is_unconfirmed_and_clicked_once",
        "a_page_stalled_past_the_deadline_is_never_clicked",
        "a_main_thread_stalled_past_the_deadline_never_clicks",
        "the_windows_own_page_takes_orders_once_a_second_page_is_attached",
    ];

    fn sleep(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    /// A new document for every test, so none inherits what another left behind.
    fn page(win: &Win) {
        eval(win, "(function(){window.OLD=1;location.replace('about:blank?'+Math.random());return '1'})()").expect("reload");
        until(
            win,
            "typeof window.OLD+' '+document.readyState",
            "undefined complete",
        );
        fill(win);
    }

    fn fill(win: &Win) {
        eval(
            win,
            "(function(){document.body.innerHTML='<textarea id=t style=\"position:fixed;left:0;top:200px;width:300px;height:80px\"></textarea><button id=b style=\"position:fixed;left:20px;top:20px;width:200px;height:100px\">go</button>';window.K=[];window.C=[0,0,0];addEventListener('keydown',function(e){K.push(e.key)});b.addEventListener('mousedown',function(){C[0]++});b.addEventListener('mouseup',function(){C[1]++});b.addEventListener('click',function(){C[2]++});return '1'})()",
        )
        .expect("page");
    }

    fn until(win: &Win, js: &str, want: &str) {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let got = eval(win, js).unwrap_or_else(|e| format!("error {e}"));
            if got == want {
                return;
            }
            assert!(Instant::now() < end, "{js}: ACTUAL {got} EXPECTED {want}");
            sleep(20);
        }
    }

    fn click(win: &Win) -> (Result<Value, String>, Duration) {
        let start = Instant::now();
        let reply = order(win, "click", json!({"x": 120, "y": 70}));
        println!("    click: {reply:?} after {:?}", start.elapsed());
        (reply, start.elapsed())
    }

    fn keys_reach_the_page_by_name(win: &Win) {
        eval(
            win,
            "(function(){t.value='one two';t.focus();t.setSelectionRange(3,3);return '1'})()",
        )
        .unwrap();
        let keys = [
            ("up", "ArrowUp"),
            ("down", "ArrowDown"),
            ("left", "ArrowLeft"),
            ("right", "ArrowRight"),
            ("home", "Home"),
            ("end", "End"),
            ("pageup", "PageUp"),
            ("pagedown", "PageDown"),
            ("forwarddelete", "Delete"),
            ("delete", "Backspace"),
            ("f1", "F1"),
            ("f5", "F5"),
            ("f12", "F12"),
            ("escape", "Escape"),
            ("tab", "Tab"),
        ];
        for (key, _) in keys {
            order(win, "key", json!({"key": key})).unwrap_or_else(|e| panic!("{key}: {e}"));
        }
        let want = keys.map(|(_, name)| name).join(",");
        until(win, "K.join(',')", &want);
    }

    fn keys_edit_a_text_field(win: &Win) {
        eval(win, "(function(){t.value='';t.focus();return '1'})()").unwrap();
        order(win, "type", json!({"text": "abcd"})).unwrap();
        until(win, "t.value", "abcd");
        for key in ["left", "left", "forwarddelete"] {
            order(win, "key", json!({"key": key})).unwrap();
        }
        until(win, "t.value+'|'+t.selectionStart", "abd|2");
        order(win, "key", json!({"key": "delete"})).unwrap();
        until(win, "t.value+'|'+t.selectionStart", "ad|1");
        order(win, "key", json!({"key": "shift+right"})).unwrap();
        until(win, "t.selectionStart+'-'+t.selectionEnd", "1-2");
        order(win, "key", json!({"key": "cmd+left"})).unwrap();
        until(win, "t.selectionStart+'-'+t.selectionEnd", "0-0");
    }

    fn an_edit_chord_reaches_the_page_first_and_then_edits(win: &Win) {
        eval(win, "(function(){t.value='one two';t.focus();t.setSelectionRange(1,1);addEventListener('keydown',window.takes=function(e){if(e.metaKey){e.preventDefault();window.took=e.key}});return '1'})()").unwrap();
        order(win, "key", json!({"key": "cmd+a"})).unwrap();
        until(win, "took+' '+t.selectionStart+'-'+t.selectionEnd", "a 1-1");
        eval(
            win,
            "(function(){removeEventListener('keydown',takes);return '1'})()",
        )
        .unwrap();
        order(win, "key", json!({"key": "cmd+a"})).unwrap();
        until(win, "t.selectionStart+'-'+t.selectionEnd", "0-7");
        let refused = order(win, "key", json!({"key": "cmd+c"})).unwrap_err();
        assert!(refused.contains("clipboard_consent"), "{refused}");
        // The clipboard of a person at this Mac stays theirs; a CI machine has nobody's.
        if std::env::var_os("CI").is_some() {
            order(win, "key", json!({"key": "cmd+c", "clipboard": true})).unwrap();
            order(win, "key", json!({"key": "right"})).unwrap();
            until(win, "t.selectionStart+'-'+t.selectionEnd", "7-7");
            order(win, "key", json!({"key": "cmd+v"})).unwrap();
            until(win, "t.value", "one twoone two");
        }
    }

    fn an_edit_chord_reaches_the_frame_that_holds_the_caret(win: &Win) {
        for sandbox in ["", "allow-same-origin"] {
            eval(win, &format!("(function(){{var old=document.getElementById('f');if(old)old.remove();f=document.createElement('iframe');f.id='f';if('{sandbox}')f.setAttribute('sandbox','{sandbox}');document.body.append(f);var d=f.contentDocument;d.body.innerHTML='<textarea>in a frame</textarea>';inner=d.querySelector('textarea');f.focus();inner.focus();inner.setSelectionRange(0,0);return '1'}})()")).unwrap();
            until(
                win,
                "String(f.contentDocument.activeElement===inner)",
                "true",
            );
            order(win, "key", json!({"key": "cmd+a"})).unwrap();
            until(win, "inner.selectionStart+'-'+inner.selectionEnd", "0-10");
        }
    }

    /// The first test, as it mutes the tooltips for the others. A tooltip's window far outside the screen comes on before the
    /// muting and never after it, on every Mac.
    fn a_hidden_session_shows_no_tooltip(win: &Win) {
        assert!(
            tooltip_panel_shows(win),
            "no tooltip window comes on at all"
        );
        if std::env::var_os("CI").is_some() {
            a_hovered_control_shows_a_tooltip_until_it_is_muted(win);
        }
        mute_tooltips();
        assert!(!tooltip_panel_shows(win), "a muted tooltip window came on");
    }

    /// On CI only, with the window on the screen: it first shows a real tooltip, which proves that the muted half could
    /// have failed. AppKit shows none for a window that is not on a screen, nor away from the real pointer, which this
    /// test therefore moves.
    fn a_hovered_control_shows_a_tooltip_until_it_is_muted(win: &Win) {
        eval(win, "(function(){document.body.innerHTML='<p id=a title=one style=\"position:absolute;left:20px;top:20px;width:200px;height:60px\">a</p><p id=b title=two style=\"position:absolute;left:20px;top:200px;width:200px;height:60px\">b</p>';return '1'})()").unwrap();
        let window = win.app_handle().get_window("main").unwrap();
        let scale = window.scale_factor().unwrap();
        let hover = |y: i32| {
            let at = window.inner_position().unwrap().to_logical::<f64>(scale);
            // SAFETY: a plain C call with a point by value.
            unsafe {
                CGWarpMouseCursorPosition(Point(at.x + 80.0, at.y + f64::from(y)));
            }
            for x in [60, 70, 80] {
                order(win, "move", json!({"x": x, "y": y})).unwrap();
            }
        };
        let most_shown = |within: u64| {
            let end = Instant::now() + Duration::from_millis(within);
            let mut most = 0;
            while Instant::now() < end {
                most = most.max(tooltips_shown(win, true));
                sleep(100);
            }
            most
        };
        window.show().unwrap();
        sleep(1000);
        tooltips_shown(win, true);
        hover(50);
        assert_eq!(
            most_shown(5000),
            1,
            "this Mac shows no tooltip at all: {}",
            tooltip_state(win)
        );
        mute_tooltips();
        hover(500);
        sleep(3000);
        for y in [50, 230, 50, 230] {
            hover(y);
            assert_eq!(most_shown(2000), 0, "a muted tooltip was shown");
        }
        window.hide().unwrap();
    }

    fn a_click_is_confirmed_and_seen_once(win: &Win) {
        let (reply, _) = click(win);
        assert_eq!(reply.unwrap(), json!({"ok": true, "effect": "confirmed"}));
        until(win, "C.join()", "1,1,1");
    }

    /// Reading the page is not a person acting: it neither counts as a click nor cancels one.
    fn a_click_still_counts_while_the_page_is_read(win: &Win) {
        let acted = "String(navigator.userActivation.isActive)";
        assert_eq!(
            eval(win, acted).unwrap(),
            "false",
            "a read counts as a click"
        );
        eval(win, "(function(){window.A='';b.addEventListener('click',function(){setTimeout(function(){A=String(navigator.userActivation.isActive)},200)});return '1'})()").unwrap();
        click(win).0.unwrap();
        order(win, "wait", json!({"selector": "#b", "timeoutMs": 2000})).unwrap();
        until(win, "A", "true");
    }

    fn a_click_the_page_hides_is_unconfirmed(win: &Win) {
        eval(win, "(function(){window.H=0;window.__hide=function(e){H++;e.stopImmediatePropagation()};addEventListener('mouseup',__hide,true);return '1'})()").unwrap();
        let (reply, _) = click(win);
        eval(
            win,
            "(function(){removeEventListener('mouseup',__hide,true);return '1'})()",
        )
        .unwrap();
        assert_eq!(reply.unwrap(), json!({"ok": true, "effect": "unconfirmed"}));
        until(win, "H+','+C[0]", "1,1");
    }

    fn a_click_that_navigates_is_unconfirmed_and_the_next_page_takes_orders(win: &Win) {
        eval(win, "(function(){window.OLD=1;addEventListener('mouseup',function(e){e.stopImmediatePropagation();location.href='about:blank?next'},true);return '1'})()").unwrap();
        let (reply, _) = click(win);
        assert_eq!(reply.unwrap(), json!({"ok": true, "effect": "unconfirmed"}));
        until(
            win,
            "typeof window.OLD+' '+document.readyState",
            "undefined complete",
        );
        fill(win);
        a_click_is_confirmed_and_seen_once(win);
    }

    fn a_slow_page_after_the_click_is_unconfirmed_and_clicked_once(win: &Win) {
        eval(win, "(function(){b.addEventListener('mousedown',function(){var e=Date.now()+4000;while(Date.now()<e);});return '1'})()").unwrap();
        let (reply, took) = click(win);
        assert_eq!(reply.unwrap(), json!({"ok": true, "effect": "unconfirmed"}));
        assert!(took < Duration::from_secs(10), "{took:?}");
        until(win, "C.join()", "1,1,1");
        sleep(500);
        until(win, "C.join()", "1,1,1");
    }

    fn never_clicked(win: &Win, reply: Result<Value, String>, took: Duration) {
        let error = reply.unwrap_err();
        assert!(error.contains("was not dispatched"), "{error}");
        assert!(took < Duration::from_secs(15), "{took:?}");
        until(win, "C.join()", "0,0,0");
        sleep(1500);
        until(win, "C.join()", "0,0,0");
    }

    fn a_page_stalled_past_the_deadline_is_never_clicked(win: &Win) {
        eval(win, "(function(){setTimeout(function(){var e=Date.now()+12000;while(Date.now()<e);},0);return '1'})()").unwrap();
        sleep(200);
        let (reply, took) = click(win);
        never_clicked(win, reply, took);
    }

    fn a_main_thread_stalled_past_the_deadline_never_clicks(win: &Win) {
        win.run_on_main_thread(|| sleep(12_000)).unwrap();
        sleep(200);
        let (reply, took) = click(win);
        never_clicked(win, reply, took);
    }

    fn the_windows_own_page_takes_orders_once_a_second_page_is_attached(win: &Win) {
        let blank = || WebviewUrl::External("about:blank".parse().unwrap());
        win.add_child(
            WebviewBuilder::new("side", blank()).incognito(true),
            LogicalPosition::new(400.0, 300.0),
            LogicalSize::new(200.0, 100.0),
        )
        .expect("second page");
        let app = win.app_handle();
        assert!(app.get_webview_window("main").is_none());
        assert!(Win::find(app, "side").is_none());
        let found = Win::find(app, "main").expect("the window's own page");
        let (reply, _) = click(&found);
        assert_eq!(reply.unwrap()["ok"], json!(true));
        until(&found, "C.join()", "1,1,1");
        until(win, "C.join()", "1,1,1");
    }

    pub fn main() {
        if std::env::args().any(|a| a == "--list") {
            if !std::env::args().any(|a| a == "--ignored") {
                NAMES.iter().for_each(|n| println!("{n}: test"));
            }
            return;
        }
        let mut app = tauri::Builder::<Wry>::new()
            .build(mock_context(noop_assets()))
            .expect("app");
        app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
        let win = WebviewWindowBuilder::new(
            &app,
            "main",
            WebviewUrl::External("about:blank".parse().unwrap()),
        )
        .inner_size(800.0, 600.0)
        .visible(false)
        .focused(false)
        .incognito(true)
        .build()
        .expect("window");
        let win = Win::from(&win);
        std::thread::spawn(move || {
            let tests: [fn(&Win); 13] = [
                a_hidden_session_shows_no_tooltip,
                keys_reach_the_page_by_name,
                keys_edit_a_text_field,
                an_edit_chord_reaches_the_page_first_and_then_edits,
                an_edit_chord_reaches_the_frame_that_holds_the_caret,
                a_click_is_confirmed_and_seen_once,
                a_click_still_counts_while_the_page_is_read,
                a_click_the_page_hides_is_unconfirmed,
                a_click_that_navigates_is_unconfirmed_and_the_next_page_takes_orders,
                a_slow_page_after_the_click_is_unconfirmed_and_clicked_once,
                a_page_stalled_past_the_deadline_is_never_clicked,
                a_main_thread_stalled_past_the_deadline_never_clicks,
                the_windows_own_page_takes_orders_once_a_second_page_is_attached,
            ];
            println!("running {} tests", tests.len());
            let mut failed = 0;
            for (name, test) in NAMES.iter().zip(tests) {
                let done = catch_unwind(AssertUnwindSafe(|| {
                    order(&win, "focus", json!({})).expect("focus");
                    page(&win);
                    test(&win)
                }));
                println!(
                    "test {name} ... {}",
                    if done.is_ok() { "ok" } else { "FAILED" }
                );
                failed += usize::from(done.is_err());
            }
            println!(
                "test result: {}. {} passed; {failed} failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s",
                if failed == 0 { "ok" } else { "FAILED" },
                tests.len() - failed
            );
            std::process::exit(if failed == 0 { 0 } else { 101 });
        });
        app.run(|_, _| {});
    }
}
