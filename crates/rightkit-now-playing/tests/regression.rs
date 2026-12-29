//! Behavioral regression tests for `rightkit-now-playing`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_now_playing::{
    file_url, Artwork, Command, Config, Direction, Error, NowPlaying, Source, State, Track,
};

#[test]
fn file_url_percent_encodes_unix_windows_and_utf8_paths() {
    assert_eq!(
        file_url(Path::new("/Users/ada/Music/cover art #1?.png")),
        "file:///Users/ada/Music/cover%20art%20%231%3F.png"
    );
    assert_eq!(
        file_url(Path::new(r"C:\Users\ada\cover art.jpg")),
        "file:///C:/Users/ada/cover%20art.jpg"
    );
    assert_eq!(
        file_url(Path::new("covers/track_01-final~1.png")),
        "file:///covers/track_01-final~1.png"
    );
    assert_eq!(
        file_url(Path::new("/tmp/café.png")),
        "file:///tmp/caf%C3%A9.png"
    );
}

#[test]
fn config_and_value_types_preserve_defaults_and_builder_fields() {
    let cfg = Config::native("right_play", "PlayRight");
    assert_eq!(cfg.dbus_name, "right_play");
    assert_eq!(cfg.display_name, "PlayRight");
    assert_eq!(cfg.window_handle, None);
    assert_eq!(cfg.source, Source::Native);

    let with_hwnd = cfg.with_window_handle(0x1234);
    assert_eq!(with_hwnd.window_handle, Some(0x1234));
    assert_eq!(with_hwnd.source, Source::Native);

    let track = Track::default();
    assert_eq!(track.title, None);
    assert_eq!(track.artist, None);
    assert_eq!(track.album, None);
    assert_eq!(track.artwork, None);
    assert_eq!(track.duration, None);

    let populated = Track {
        title: Some("Track".into()),
        artist: Some("Artist".into()),
        album: Some("Album".into()),
        artwork: Some(Artwork::File(PathBuf::from("/tmp/cover.png"))),
        duration: Some(Duration::from_secs(180)),
    };
    assert_eq!(
        populated.artwork,
        Some(Artwork::File(PathBuf::from("/tmp/cover.png")))
    );
    assert_ne!(
        populated.artwork,
        Some(Artwork::Url("https://example.com/cover.png".into()))
    );

    assert_eq!(State::Stopped, State::Stopped);
    assert_eq!(
        State::Playing {
            position: Some(Duration::from_secs(5))
        },
        State::Playing {
            position: Some(Duration::from_secs(5))
        }
    );
    assert_eq!(
        Command::SeekBy(Direction::Forward, Duration::from_secs(10)),
        Command::SeekBy(Direction::Forward, Duration::from_secs(10))
    );
}

#[test]
fn webview_source_is_refused_without_leaking_process_registration_claim() {
    let cfg = Config {
        dbus_name: "right_webview".into(),
        display_name: "WebView Player".into(),
        window_handle: Some(1),
        source: Source::WebView,
    };

    let first = NowPlaying::register(cfg.clone(), |_| {});
    let err1 = first.err().expect("WebView registration must fail");
    assert!(
        matches!(err1, Error::WebViewOwnsKeys),
        "expected WebViewOwnsKeys, got {err1:?}"
    );
    assert!(err1.to_string().contains("web view"));

    // A second refusal must still report WebViewOwnsKeys (not AlreadyRegistered).
    let second = NowPlaying::register(cfg, |_| {});
    let err2 = second.err().expect("second WebView registration must fail");
    assert!(
        matches!(err2, Error::WebViewOwnsKeys),
        "expected WebViewOwnsKeys on retry, got {err2:?}"
    );
}

#[cfg(windows)]
#[test]
fn windows_registration_without_window_handle_fails_without_leaking_claim() {
    let cfg = Config::native("right_play", "PlayRight");
    assert_eq!(cfg.window_handle, None);

    let first = NowPlaying::register(cfg.clone(), |_| {});
    let err1 = first.err().expect("missing HWND must fail on Windows");
    assert!(
        matches!(err1, Error::MissingWindowHandle),
        "expected MissingWindowHandle, got {err1:?}"
    );
    assert!(err1.to_string().contains("window handle"));

    let second = NowPlaying::register(cfg, |_| {});
    let err2 = second.err().expect("second missing HWND must fail");
    assert!(
        matches!(err2, Error::MissingWindowHandle),
        "expected MissingWindowHandle on retry, got {err2:?}"
    );
}
