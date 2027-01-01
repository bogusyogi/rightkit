//! Linux: MPRIS stays on `souvlaki`, which owns the D-Bus service.

use std::time::Duration;

use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};

use crate::{Command, Config, Direction, Error, State, Track};

fn backend(error: impl std::fmt::Debug) -> Error {
    Error::Backend(format!("{error:?}"))
}

fn direction(d: SeekDirection) -> Direction {
    match d {
        SeekDirection::Forward => Direction::Forward,
        SeekDirection::Backward => Direction::Backward,
    }
}

#[allow(unreachable_patterns)]
fn command(event: MediaControlEvent) -> Option<Command> {
    Some(match event {
        MediaControlEvent::Play => Command::Play,
        MediaControlEvent::Pause => Command::Pause,
        MediaControlEvent::Toggle => Command::Toggle,
        MediaControlEvent::Next => Command::Next,
        MediaControlEvent::Previous => Command::Previous,
        MediaControlEvent::Stop => Command::Stop,
        MediaControlEvent::Seek(d) => Command::Seek(direction(d)),
        MediaControlEvent::SeekBy(d, by) => Command::SeekBy(direction(d), by),
        MediaControlEvent::SetPosition(MediaPosition(at)) => Command::SetPosition(at),
        MediaControlEvent::SetVolume(v) => Command::SetVolume(v.clamp(0.0, 1.0)),
        MediaControlEvent::OpenUri(uri) => Command::OpenUri(uri),
        MediaControlEvent::Raise => Command::Raise,
        MediaControlEvent::Quit => Command::Quit,
        _ => return None,
    })
}

pub(crate) struct Controls(MediaControls);

impl Controls {
    pub(crate) fn new(config: &Config) -> Result<Self, Error> {
        MediaControls::new(PlatformConfig {
            dbus_name: &config.dbus_name,
            display_name: &config.display_name,
            hwnd: None,
        })
        .map(Self)
        .map_err(backend)
    }

    pub(crate) fn attach(
        &mut self,
        handler: impl Fn(Command) + Send + 'static,
    ) -> Result<(), Error> {
        self.0
            .attach(move |event| {
                if let Some(command) = command(event) {
                    handler(command);
                }
            })
            .map_err(backend)
    }

    pub(crate) fn set_track(&mut self, track: &Track) -> Result<(), Error> {
        let cover = track.artwork.as_ref().map(crate::Artwork::url);
        self.0
            .set_metadata(MediaMetadata {
                title: track.title.as_deref(),
                album: track.album.as_deref(),
                artist: track.artist.as_deref(),
                cover_url: cover.as_deref(),
                duration: track.duration,
            })
            .map_err(backend)
    }

    pub(crate) fn set_state(&mut self, state: State) -> Result<(), Error> {
        let at = |position: Option<Duration>| position.map(MediaPosition);
        self.0
            .set_playback(match state {
                State::Stopped => MediaPlayback::Stopped,
                State::Paused { position } => MediaPlayback::Paused {
                    progress: at(position),
                },
                State::Playing { position } => MediaPlayback::Playing {
                    progress: at(position),
                },
            })
            .map_err(backend)
    }

    pub(crate) fn set_volume(&mut self, volume: f64) -> Result<(), Error> {
        self.0.set_volume(volume.clamp(0.0, 1.0)).map_err(backend)
    }
}
