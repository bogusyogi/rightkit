//! Windows: `SystemMediaTransportControls` of the app's window.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use windows::core::{Ref, HSTRING};
use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
    SystemMediaTransportControls, SystemMediaTransportControlsButton,
    SystemMediaTransportControlsButtonPressedEventArgs, SystemMediaTransportControlsDisplayUpdater,
    SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::StorageFile;
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;

use crate::{Artwork, Command, Config, Direction, Error, State, Track};

fn backend(error: windows::core::Error) -> Error {
    Error::Backend(format!("{error:?}"))
}

pub(crate) struct Controls {
    controls: SystemMediaTransportControls,
    updater: SystemMediaTransportControlsDisplayUpdater,
    timeline: SystemMediaTransportControlsTimelineProperties,
    /// (button, position) handler tokens.
    handlers: Option<(i64, i64)>,
}

fn pressed(button: SystemMediaTransportControlsButton) -> Option<Command> {
    use SystemMediaTransportControlsButton as Button;
    Some(match button {
        Button::Play => Command::Play,
        Button::Pause => Command::Pause,
        Button::Stop => Command::Stop,
        Button::Next => Command::Next,
        Button::Previous => Command::Previous,
        Button::FastForward => Command::Seek(Direction::Forward),
        Button::Rewind => Command::Seek(Direction::Backward),
        _ => return None,
    })
}

fn artwork(art: &Artwork) -> windows::core::Result<RandomAccessStreamReference> {
    match art {
        // The path itself: a percent-encoded `file://` URL is not a file name.
        Artwork::File(path) => {
            let native = path.to_string_lossy().replace('/', "\\");
            let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(native))?.join()?;
            RandomAccessStreamReference::CreateFromFile(&file)
        }
        Artwork::Url(url) => {
            RandomAccessStreamReference::CreateFromUri(&Uri::CreateUri(&HSTRING::from(url))?)
        }
    }
}

impl Controls {
    pub(crate) fn new(config: &Config) -> Result<Self, Error> {
        let window = config.window_handle.ok_or(Error::MissingWindowHandle)?;
        let create = || -> windows::core::Result<Self> {
            let interop = windows::core::factory::<
                SystemMediaTransportControls,
                ISystemMediaTransportControlsInterop,
            >()?;
            // SAFETY: the handle is the caller's window; a bad one is an error, not memory.
            let controls: SystemMediaTransportControls =
                unsafe { interop.GetForWindow(HWND(window as *mut _)) }?;
            Ok(Self {
                updater: controls.DisplayUpdater()?,
                timeline: SystemMediaTransportControlsTimelineProperties::new()?,
                controls,
                handlers: None,
            })
        };
        create().map_err(backend)
    }

    pub(crate) fn attach(
        &mut self,
        handler: impl Fn(Command) + Send + 'static,
    ) -> Result<(), Error> {
        let handler = Arc::new(Mutex::new(handler));
        let mut attach = || -> windows::core::Result<()> {
            let controls = &self.controls;
            controls.SetIsEnabled(true)?;
            controls.SetIsPlayEnabled(true)?;
            controls.SetIsPauseEnabled(true)?;
            controls.SetIsStopEnabled(true)?;
            controls.SetIsNextEnabled(true)?;
            controls.SetIsPreviousEnabled(true)?;
            controls.SetIsFastForwardEnabled(true)?;
            controls.SetIsRewindEnabled(true)?;
            self.updater.SetType(MediaPlaybackType::Music)?;
            let buttons = handler.clone();
            let button = controls.ButtonPressed(&TypedEventHandler::new(
                move |_, args: Ref<'_, SystemMediaTransportControlsButtonPressedEventArgs>| {
                    if let Some(command) = pressed(args.ok()?.Button()?) {
                        (buttons.lock().unwrap_or_else(PoisonError::into_inner))(command);
                    }
                    Ok(())
                },
            ))?;
            let positions = handler.clone();
            let position = controls.PlaybackPositionChangeRequested(&TypedEventHandler::new(
                move |_, args: Ref<'_, PlaybackPositionChangeRequestedEventArgs>| {
                    let at = Duration::from(args.ok()?.RequestedPlaybackPosition()?);
                    (positions.lock().unwrap_or_else(PoisonError::into_inner))(
                        Command::SetPosition(at),
                    );
                    Ok(())
                },
            ))?;
            self.handlers = Some((button, position));
            Ok(())
        };
        attach().map_err(backend)
    }

    pub(crate) fn set_track(&mut self, track: &Track) -> Result<(), Error> {
        let publish = || -> windows::core::Result<()> {
            let music = self.updater.MusicProperties()?;
            if let Some(title) = &track.title {
                music.SetTitle(&HSTRING::from(title))?;
            }
            if let Some(artist) = &track.artist {
                music.SetArtist(&HSTRING::from(artist))?;
            }
            if let Some(album) = &track.album {
                music.SetAlbumTitle(&HSTRING::from(album))?;
            }
            if let Some(art) = &track.artwork {
                self.updater.SetThumbnail(&artwork(art)?)?;
            }
            let end = TimeSpan::from(track.duration.unwrap_or_default());
            self.timeline.SetStartTime(TimeSpan::default())?;
            self.timeline.SetMinSeekTime(TimeSpan::default())?;
            self.timeline.SetEndTime(end)?;
            self.timeline.SetMaxSeekTime(end)?;
            self.controls.UpdateTimelineProperties(&self.timeline)?;
            self.updater.Update()
        };
        publish().map_err(backend)
    }

    pub(crate) fn set_state(&mut self, state: State) -> Result<(), Error> {
        let (status, position) = match state {
            State::Stopped => (MediaPlaybackStatus::Stopped, None),
            State::Paused { position } => (MediaPlaybackStatus::Paused, position),
            State::Playing { position } => (MediaPlaybackStatus::Playing, position),
        };
        let publish = || -> windows::core::Result<()> {
            self.controls.SetPlaybackStatus(status)?;
            self.timeline
                .SetPosition(TimeSpan::from(position.unwrap_or_default()))?;
            self.controls.UpdateTimelineProperties(&self.timeline)
        };
        publish().map_err(backend)
    }

    /// SMTC has no volume.
    pub(crate) fn set_volume(&mut self, _volume: f64) -> Result<(), Error> {
        Ok(())
    }
}

impl Drop for Controls {
    fn drop(&mut self) {
        // A window already gone makes these fail; there is nothing left to detach then.
        let _ = self.controls.SetIsEnabled(false);
        if let Some((button, position)) = self.handlers.take() {
            let _ = self.controls.RemoveButtonPressed(button);
            let _ = self
                .controls
                .RemovePlaybackPositionChangeRequested(position);
        }
    }
}
