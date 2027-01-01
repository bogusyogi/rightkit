//! The Windows and macOS backends against `souvlaki` 0.9 on the same machine: publish the same track with
//! each, and read back what the system then holds.

#![cfg(any(windows, target_os = "macos"))]

use std::time::Duration;

use rightkit_now_playing::{Config, NowPlaying, State, Track};
use souvlaki::{MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};

const TITLE: &str = "Parity \u{2014} title";
const ARTIST: &str = "Artist";
const ALBUM: &str = "Album";

fn track() -> Track {
    Track {
        title: Some(TITLE.into()),
        artist: Some(ARTIST.into()),
        album: Some(ALBUM.into()),
        artwork: None,
        duration: Some(Duration::from_secs(215)),
    }
}

fn theirs_publish(controls: &mut MediaControls) {
    controls.attach(|_| {}).expect("attach");
    controls
        .set_metadata(MediaMetadata {
            title: Some(TITLE),
            artist: Some(ARTIST),
            album: Some(ALBUM),
            cover_url: None,
            duration: Some(Duration::from_secs(215)),
        })
        .expect("metadata");
    controls
        .set_playback(MediaPlayback::Paused {
            progress: Some(MediaPosition(Duration::from_secs(7))),
        })
        .expect("playback");
}

fn ours_publish(now: &mut NowPlaying) {
    now.set_track(&track()).expect("track");
    now.set_state(State::Paused {
        position: Some(Duration::from_secs(7)),
    })
    .expect("state");
}

#[cfg(target_os = "macos")]
mod system {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;

    /// The published dictionary as text, the playback state and which commands are on.
    pub fn read() -> (String, usize, Vec<bool>) {
        // SAFETY: class methods and properties of the MediaPlayer framework.
        unsafe {
            let center: Retained<AnyObject> =
                msg_send![class!(MPNowPlayingInfoCenter), defaultCenter];
            let info: Option<Retained<AnyObject>> = msg_send![&center, nowPlayingInfo];
            let mut entries: Vec<String> = Vec::new();
            if let Some(info) = info {
                let keys: Retained<AnyObject> = msg_send![&info, allKeys];
                let count: usize = msg_send![&keys, count];
                for index in 0..count {
                    let key: Retained<AnyObject> = msg_send![&keys, objectAtIndex: index];
                    let value: Retained<AnyObject> = msg_send![&info, objectForKey: &*key];
                    let key: Retained<NSString> = msg_send![&key, description];
                    let value: Retained<NSString> = msg_send![&value, description];
                    entries.push(format!("{key}={value}"));
                }
            }
            entries.sort();
            let state: usize = msg_send![&center, playbackState];
            let commands: Retained<AnyObject> =
                msg_send![class!(MPRemoteCommandCenter), sharedCommandCenter];
            let all: [Retained<AnyObject>; 6] = [
                msg_send![&commands, togglePlayPauseCommand],
                msg_send![&commands, playCommand],
                msg_send![&commands, pauseCommand],
                msg_send![&commands, previousTrackCommand],
                msg_send![&commands, nextTrackCommand],
                msg_send![&commands, changePlaybackPositionCommand],
            ];
            let on = all.iter().map(|c| msg_send![c, isEnabled]).collect();
            (entries.join("\n"), state, on)
        }
    }

    pub fn reset() {
        // SAFETY: setters that accept nil and any playback state.
        unsafe {
            let center: Retained<AnyObject> =
                msg_send![class!(MPNowPlayingInfoCenter), defaultCenter];
            let _: () = msg_send![&center, setNowPlayingInfo: None::<&AnyObject>];
            let _: () = msg_send![&center, setPlaybackState: 0usize];
        }
    }
}

#[cfg(windows)]
mod system {
    use windows::core::w;
    use windows::Media::SystemMediaTransportControls;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
    };

    /// A hidden top-level window.
    pub struct Window(pub HWND);

    impl Window {
        pub fn new() -> Self {
            // SAFETY: a window of a system class, destroyed on drop.
            let window = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    w!("rk parity"),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    100,
                    100,
                    None,
                    None,
                    None,
                    None,
                )
            };
            Self(window.expect("window"))
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            // SAFETY: the window made above.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    /// Enabled flags, status, and the music properties of the window's controls.
    pub fn read(window: &Window) -> (Vec<bool>, i32, [String; 3]) {
        let interop = windows::core::factory::<
            SystemMediaTransportControls,
            ISystemMediaTransportControlsInterop,
        >()
        .expect("interop");
        // SAFETY: a live window.
        let controls: SystemMediaTransportControls =
            unsafe { interop.GetForWindow(window.0) }.expect("controls");
        let music = controls
            .DisplayUpdater()
            .and_then(|u| u.MusicProperties())
            .expect("properties");
        let on = [
            controls.IsEnabled(),
            controls.IsPlayEnabled(),
            controls.IsPauseEnabled(),
            controls.IsStopEnabled(),
            controls.IsNextEnabled(),
            controls.IsPreviousEnabled(),
            controls.IsFastForwardEnabled(),
            controls.IsRewindEnabled(),
        ]
        .into_iter()
        .map(|v| v.expect("flag"))
        .collect();
        (
            on,
            controls.PlaybackStatus().expect("status").0,
            [
                music.Title().expect("title").to_string(),
                music.Artist().expect("artist").to_string(),
                music.AlbumTitle().expect("album").to_string(),
            ],
        )
    }
}

// One publishing test per system: the media session belongs to the whole process.

#[cfg(target_os = "macos")]
#[test]
fn published_track_state_and_commands_match_souvlaki() {
    system::reset();
    let mut theirs = MediaControls::new(PlatformConfig {
        dbus_name: "rk_parity",
        display_name: "Parity",
        hwnd: None,
    })
    .expect("souvlaki");
    theirs_publish(&mut theirs);
    let expected = system::read();
    drop(theirs);
    let detached = system::read().2;

    system::reset();
    let mut ours =
        NowPlaying::register(Config::native("rk_parity", "Parity"), |_| {}).expect("register");
    ours_publish(&mut ours);
    let actual = system::read();
    assert!(
        expected.0.contains(TITLE),
        "nothing was published: {}",
        expected.0
    );
    assert_eq!(actual, expected);
    drop(ours);
    assert_eq!(system::read().2, detached, "commands after detaching");
}

#[cfg(windows)]
#[test]
fn published_track_state_and_controls_match_souvlaki() {
    let first = system::Window::new();
    let mut theirs = MediaControls::new(PlatformConfig {
        dbus_name: "rk_parity",
        display_name: "Parity",
        hwnd: Some(first.0 .0),
    })
    .expect("souvlaki");
    theirs_publish(&mut theirs);
    let expected = system::read(&first);

    let second = system::Window::new();
    let config = Config::native("rk_parity", "Parity").with_window_handle(second.0 .0 as usize);
    let mut ours = NowPlaying::register(config, |_| {}).expect("register");
    ours_publish(&mut ours);
    assert_eq!(expected.2[0], TITLE, "nothing was published");
    assert_eq!(system::read(&second), expected);
    drop(ours);
    assert!(!system::read(&second).0[0], "still enabled after detaching");
}

#[test]
#[ignore = "needs an interactive desktop session: press play/pause on the system media control within 30 s"]
fn a_media_key_reaches_the_handler() {
    let (sent, received) = std::sync::mpsc::channel();
    let config = Config::native("rk_parity", "Parity");
    #[cfg(windows)]
    let window = system::Window::new();
    #[cfg(windows)]
    let config = config.with_window_handle(window.0 .0 as usize);
    let mut now = NowPlaying::register(config, move |command| {
        let _ = sent.send(command);
    })
    .expect("register");
    ours_publish(&mut now);
    received
        .recv_timeout(Duration::from_secs(30))
        .expect("no command arrived");
}
