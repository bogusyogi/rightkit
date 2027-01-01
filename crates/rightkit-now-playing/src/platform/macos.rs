//! macOS: `MPNowPlayingInfoCenter` and `MPRemoteCommandCenter`.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSNumber, NSSize, NSString, NSURL};

use crate::{Command, Config, Error, State, Track};

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

#[link(name = "MediaPlayer", kind = "framework")]
unsafe extern "C" {
    static MPMediaItemPropertyTitle: &'static NSString;
    static MPMediaItemPropertyArtist: &'static NSString;
    static MPMediaItemPropertyAlbumTitle: &'static NSString;
    static MPMediaItemPropertyArtwork: &'static NSString;
    static MPMediaItemPropertyPlaybackDuration: &'static NSString;
    static MPNowPlayingInfoPropertyElapsedPlaybackTime: &'static NSString;
}

const PLAYING: usize = 1;
const PAUSED: usize = 2;
const STOPPED: usize = 3;
const HANDLED: isize = 0;

/// Counts publications, so artwork that loads late does not land on the next track.
static PUBLICATION: AtomicUsize = AtomicUsize::new(0);

fn center() -> Retained<AnyObject> {
    // SAFETY: a class method returning the shared object.
    unsafe { msg_send![class!(MPNowPlayingInfoCenter), defaultCenter] }
}

fn remote_command(name: &str) -> Retained<AnyObject> {
    // SAFETY: each name is a zero-argument property of the shared command center.
    unsafe {
        let all: Retained<AnyObject> =
            msg_send![class!(MPRemoteCommandCenter), sharedCommandCenter];
        match name {
            "toggle" => msg_send![&all, togglePlayPauseCommand],
            "play" => msg_send![&all, playCommand],
            "pause" => msg_send![&all, pauseCommand],
            "previous" => msg_send![&all, previousTrackCommand],
            "next" => msg_send![&all, nextTrackCommand],
            _ => msg_send![&all, changePlaybackPositionCommand],
        }
    }
}

const COMMANDS: [&str; 6] = ["toggle", "play", "pause", "previous", "next", "position"];

/// A copy of what is published now, to change one entry of it.
fn published() -> Retained<AnyObject> {
    // SAFETY: a new mutable dictionary, filled from the current one (nil adds nothing).
    unsafe {
        let copy: Retained<AnyObject> = msg_send![class!(NSMutableDictionary), dictionary];
        let now: Option<Retained<AnyObject>> = msg_send![&center(), nowPlayingInfo];
        if let Some(now) = now {
            let _: () = msg_send![&copy, addEntriesFromDictionary: &*now];
        }
        copy
    }
}

fn put(info: &AnyObject, key: &NSString, value: &AnyObject) {
    // SAFETY: `info` is a mutable dictionary; key and value are live objects.
    unsafe {
        let _: () = msg_send![info, setObject: value, forKey: key];
    }
}

fn publish(info: &AnyObject) {
    // SAFETY: the setter takes a dictionary.
    unsafe {
        let _: () = msg_send![&center(), setNowPlayingInfo: info];
    }
}

/// The picture at `url` as a `MPMediaItemArtwork`.
fn load_artwork(url: &str) -> Option<Retained<AnyObject>> {
    let url = NSURL::URLWithString(&NSString::from_str(url))?;
    // SAFETY: `initWithContentsOfURL:` answers an image or nil.
    let image: Option<Retained<AnyObject>> = unsafe {
        let blank: Allocated<AnyObject> = msg_send![class!(NSImage), alloc];
        msg_send![blank, initWithContentsOfURL: &*url]
    };
    let image = image?;
    // SAFETY: NSImage's size.
    let size: NSSize = unsafe { msg_send![&image, size] };
    // The block owns the image and hands it out unretained, as the request handler is declared.
    let handler = RcBlock::new(move |_: NSSize| -> NonNull<AnyObject> { NonNull::from(&*image) });
    // SAFETY: the initialiser copies the block.
    unsafe {
        let blank: Allocated<AnyObject> = msg_send![class!(MPMediaItemArtwork), alloc];
        msg_send![blank, initWithBoundsSize: size, requestHandler: &*handler]
    }
}

pub(crate) struct Controls;

impl Controls {
    pub(crate) fn new(_config: &Config) -> Result<Self, Error> {
        Ok(Self)
    }

    pub(crate) fn attach(
        &mut self,
        handler: impl Fn(Command) + Send + 'static,
    ) -> Result<(), Error> {
        let handler: Arc<dyn Fn(Command)> = Arc::new(handler);
        for name in COMMANDS {
            let handler = handler.clone();
            let block = RcBlock::new(move |event: NonNull<AnyObject>| -> isize {
                let command = match name {
                    "toggle" => Command::Toggle,
                    "play" => Command::Play,
                    "pause" => Command::Pause,
                    "previous" => Command::Previous,
                    "next" => Command::Next,
                    _ => {
                        // SAFETY: this command's event is a
                        // MPChangePlaybackPositionCommandEvent.
                        let at: f64 = unsafe { msg_send![event.as_ref(), positionTime] };
                        match Duration::try_from_secs_f64(at) {
                            Ok(at) => Command::SetPosition(at),
                            Err(_) => return HANDLED,
                        }
                    }
                };
                handler(command);
                HANDLED
            });
            let command = remote_command(name);
            // SAFETY: the command copies the block and keeps its own copy.
            unsafe {
                let _: () = msg_send![&command, setEnabled: true];
                let _: Retained<AnyObject> = msg_send![&command, addTargetWithHandler: &*block];
            }
        }
        Ok(())
    }

    pub(crate) fn set_track(&mut self, track: &Track) -> Result<(), Error> {
        let counter = PUBLICATION.fetch_add(1, Ordering::SeqCst) + 1;
        autoreleasepool(|_| {
            // SAFETY: a new mutable dictionary.
            let info: Retained<AnyObject> =
                unsafe { msg_send![class!(NSMutableDictionary), dictionary] };
            // The old picture stays until the new one has loaded.
            if track.artwork.is_some() {
                // SAFETY: framework constant; `objectForKey:` answers the object or nil.
                let old: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&published(), objectForKey: MPMediaItemPropertyArtwork] };
                if let Some(old) = old {
                    // SAFETY: framework constant.
                    put(&info, unsafe { MPMediaItemPropertyArtwork }, &old);
                }
            }
            // SAFETY: framework constants.
            let texts = unsafe {
                [
                    (MPMediaItemPropertyTitle, &track.title),
                    (MPMediaItemPropertyArtist, &track.artist),
                    (MPMediaItemPropertyAlbumTitle, &track.album),
                ]
            };
            for (key, text) in texts {
                if let Some(text) = text {
                    put(&info, key, &NSString::from_str(&text.replace('\0', "")));
                }
            }
            if let Some(duration) = track.duration {
                let seconds = NSNumber::new_f64(duration.as_secs_f64());
                // SAFETY: framework constant.
                put(
                    &info,
                    unsafe { MPMediaItemPropertyPlaybackDuration },
                    &seconds,
                );
            }
            publish(&info);
        });
        if let Some(url) = track.artwork.as_ref().map(crate::Artwork::url) {
            std::thread::Builder::new()
                .name("now-playing-artwork".into())
                .spawn(move || {
                    autoreleasepool(|_| {
                        let picture = load_artwork(&url);
                        if PUBLICATION.load(Ordering::SeqCst) != counter {
                            return;
                        }
                        let info = published();
                        // SAFETY: framework constant.
                        let key = unsafe { MPMediaItemPropertyArtwork };
                        match picture {
                            Some(picture) => put(&info, key, &picture),
                            // SAFETY: `info` is a mutable dictionary.
                            None => unsafe {
                                let _: () = msg_send![&info, removeObjectForKey: key];
                            },
                        }
                        publish(&info);
                    });
                })
                .map_err(|e| Error::Backend(e.to_string()))?;
        }
        Ok(())
    }

    pub(crate) fn set_state(&mut self, state: State) -> Result<(), Error> {
        let (code, position) = match state {
            State::Stopped => (STOPPED, None),
            State::Paused { position } => (PAUSED, position),
            State::Playing { position } => (PLAYING, position),
        };
        autoreleasepool(|_| {
            // SAFETY: MPNowPlayingPlaybackState is an NSUInteger.
            unsafe {
                let _: () = msg_send![&center(), setPlaybackState: code];
            }
            if let Some(position) = position {
                let info = published();
                let seconds = NSNumber::new_f64(position.as_secs_f64());
                // SAFETY: framework constant.
                let key = unsafe { MPNowPlayingInfoPropertyElapsedPlaybackTime };
                put(&info, key, &seconds);
                publish(&info);
            }
        });
        Ok(())
    }

    /// Now Playing has no volume.
    pub(crate) fn set_volume(&mut self, _volume: f64) -> Result<(), Error> {
        Ok(())
    }
}

impl Drop for Controls {
    fn drop(&mut self) {
        for name in COMMANDS {
            let command = remote_command(name);
            // SAFETY: a nil target removes all targets.
            unsafe {
                let _: () = msg_send![&command, setEnabled: false];
                let _: () = msg_send![&command, removeTarget: None::<&AnyObject>];
            }
        }
    }
}
