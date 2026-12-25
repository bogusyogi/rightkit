use std::path::PathBuf;
use std::sync::Arc;

use rightkit_content_views::{
    store_id, Color, ContentViews, OriginPolicy, ProfileSlot, Rect, Url, ViewBackground, ViewHooks,
    ViewSpec, ViewsConfig, PAUSE_MEDIA,
};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn profile() -> ProfileSlot {
    ProfileSlot {
        data_dir: PathBuf::from("unused-profile"),
        store_id: store_id("a"),
    }
}

fn main() {
    check(
        "a store id is stable per profile",
        store_id("a") == store_id("a") && store_id("a") != store_id("b"),
    );
    let outside = Rect {
        x: -5.0,
        y: 50.0,
        width: 5000.0,
        height: 10.0,
    };
    check(
        "a rectangle is clamped into the window",
        outside.clamped(1000.0, 700.0)
            == Rect {
                x: 0.0,
                y: 50.0,
                width: 1000.0,
                height: 10.0,
            },
    );
    check("the pause request pauses media", PAUSE_MEDIA.contains("pause()"));

    // A mock app has no window named "main", so nothing is ever created or loaded.
    let app = tauri::test::mock_app();
    let views = ContentViews::new(
        app.handle().clone(),
        ViewsConfig {
            parent: "main".to_owned(),
            prefix: "view-".to_owned(),
            popup_prefix: "popup-".to_owned(),
            max_popups: 2,
        },
        ViewHooks::default(),
    );
    check(
        "labels carry the prefix",
        views.label("a") == "view-a" && views.key_of("view-a") == Some("a"),
    );
    check(
        "no view exists at the start",
        !views.exists("a") && views.keys().is_empty() && views.current_url("a").is_none(),
    );
    check(
        "an absent view cannot be hidden",
        views.hide("a") == Err("a is not open".to_owned()),
    );
    check("closing an absent view is fine", views.close("a").is_ok());

    let url = match Url::parse("https://a.example/") {
        Ok(url) => url,
        Err(e) => {
            eprintln!("FAIL: url: {e}");
            std::process::exit(1);
        }
    };
    let spec = ViewSpec {
        key: "a".to_owned(),
        url,
        profile: profile(),
        allow: Arc::new(|u: &Url| u.host_str() == Some("a.example")),
        policy: OriginPolicy::Enforce,
        user_agent: None,
        popup_title: "Sign in".to_owned(),
        background: Some(ViewBackground {
            light: Color(255, 255, 255, 255),
            dark: Color(0, 0, 0, 255),
        }),
    };
    let rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
    };
    check(
        "creating without the parent window is refused",
        views.create(spec, rect) == Err("window main is missing".to_owned()),
    );
    check(
        "the parent size needs the window",
        views.parent_size().is_err(),
    );
    check(
        "clearing a profile needs the window",
        views.clear_profile("a", profile()).is_err(),
    );
    println!("OK rightkit-content-views 0.1.0 (registry consumer, public API, tauri mock app)");
}
