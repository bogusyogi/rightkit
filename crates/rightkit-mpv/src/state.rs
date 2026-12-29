//! The player state the host sees, and the reducer that folds mpv's messages into it.

use serde::Serialize;
use serde_json::Value;

use crate::ipc::Incoming;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// The helper runs with nothing loaded.
    Idle,
    /// A source was handed over and is opening.
    Loading,
    Playing,
    Paused,
    /// The file played to its end (mpv keeps the last frame).
    Ended,
    /// Loading or playback failed, or the helper exited; see `error`.
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: i64,
    /// `audio`, `sub` or `video`.
    pub kind: String,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub selected: bool,
    pub external: bool,
}

/// A named part of the file, from its start to the next one's.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Chapter {
    pub title: String,
    pub time: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PlayerState {
    /// Bumped by every `load`. Hosts drop states whose session is older than the one they started.
    pub session: u64,
    pub status: Status,
    pub position: f64,
    pub duration: f64,
    pub volume: f64,
    pub speed: f64,
    pub buffering: bool,
    pub title: Option<String>,
    pub audio_tracks: Vec<Track>,
    pub subtitle_tracks: Vec<Track>,
    /// Subtitle timing offset in seconds (`sub-delay`).
    pub sub_delay: f64,
    pub chapters: Vec<Chapter>,
    /// The last key, click or pointer move in the picture, by the browser's key name. `input_count` grows with each.
    pub input: String,
    pub input_count: u64,
    /// What mpv reports it actually decodes with (`no` means software decode); not the option asked for.
    pub hwdec_current: Option<String>,
    /// A fixed error code: `load_failed`, `helper_exited`, `ipc_failed`.
    pub error: Option<String>,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            session: 0,
            status: Status::Idle,
            position: 0.0,
            duration: 0.0,
            volume: 100.0,
            speed: 1.0,
            buffering: false,
            title: None,
            audio_tracks: Vec::new(),
            subtitle_tracks: Vec::new(),
            sub_delay: 0.0,
            chapters: Vec::new(),
            input: String::new(),
            input_count: 0,
            hwdec_current: None,
            error: None,
        }
    }
}

/// How an applied message should be published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Publish {
    /// Nothing visible changed.
    No,
    /// Publish now.
    Now,
    /// A position tick: publish subject to the throttle.
    Tick,
}

/// The reducer. `pending` is true between a `load` and mpv's `start-file` for it: messages in that window
/// belong to the previous file and are dropped, so a stale `end-file` cannot mark the new session ended.
#[derive(Debug, Default)]
pub struct Reducer {
    pub state: PlayerState,
    pending: bool,
    paused: bool,
    idle: bool,
    pointer: Option<(Option<i64>, Option<i64>)>,
}

/// [`PlayerState::input`] for a pointer that moved over the picture.
pub const POINTER_MOVE: &str = "PointerMove";

impl Reducer {
    /// A new session starts: returns its id.
    pub fn begin(&mut self) -> u64 {
        let session = self.state.session + 1;
        let volume = self.state.volume;
        let speed = self.state.speed;
        self.state = PlayerState {
            session,
            status: Status::Loading,
            volume,
            speed,
            input_count: self.state.input_count,
            ..PlayerState::default()
        };
        self.pending = true;
        self.paused = false;
        self.idle = false;
        session
    }

    /// The helper went away.
    pub fn fail(&mut self, code: &str) {
        self.state.status = Status::Error;
        self.state.error = Some(code.to_owned());
        self.pending = false;
    }

    pub fn apply(&mut self, msg: &Incoming) -> Publish {
        match msg {
            Incoming::StartFile => {
                if self.pending {
                    self.pending = false;
                    self.state.status = Status::Loading;
                    return Publish::Now;
                }
                Publish::No
            }
            Incoming::FileLoaded => {
                if self.pending || self.state.session == 0 {
                    return Publish::No;
                }
                self.state.status = self.playing_status();
                Publish::Now
            }
            Incoming::EndFile { reason, .. } => {
                if self.pending || self.state.session == 0 {
                    return Publish::No;
                }
                match reason.as_str() {
                    "eof" => self.state.status = Status::Ended,
                    "error" => {
                        self.state.status = Status::Error;
                        self.state.error = Some("load_failed".into());
                    }
                    _ => self.state.status = Status::Idle,
                }
                Publish::Now
            }
            Incoming::Input(name) => self.input(name, Publish::Now),
            Incoming::Shutdown => {
                self.fail("helper_exited");
                Publish::Now
            }
            Incoming::Property { name, data } => self.property(name, data),
            Incoming::Reply { .. } | Incoming::Other => Publish::No,
        }
    }

    fn input(&mut self, name: &str, publish: Publish) -> Publish {
        self.state.input = name.to_owned();
        self.state.input_count += 1;
        publish
    }

    fn playing_status(&self) -> Status {
        if self.paused {
            Status::Paused
        } else {
            Status::Playing
        }
    }

    fn property(&mut self, name: &str, data: &Value) -> Publish {
        // Volume and speed are player-wide; everything else belongs to the current file.
        match name {
            "volume" => {
                if let Some(v) = data.as_f64() {
                    self.state.volume = v;
                }
                return Publish::Now;
            }
            // Only a move inside the picture counts; the first report says where the pointer already was.
            "mouse-pos" => {
                let at = data
                    .get("hover")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    .then(|| (data["x"].as_i64(), data["y"].as_i64()));
                let moved = at.is_some() && self.pointer.is_some() && at != self.pointer;
                self.pointer = at.or(self.pointer);
                return if moved {
                    self.input(POINTER_MOVE, Publish::Tick)
                } else {
                    Publish::No
                };
            }
            "speed" => {
                if let Some(v) = data.as_f64() {
                    self.state.speed = v;
                }
                return Publish::Now;
            }
            "sub-delay" => {
                if let Some(v) = data.as_f64() {
                    self.state.sub_delay = v;
                }
                return Publish::Now;
            }
            _ => {}
        }
        if self.pending || self.state.session == 0 {
            return Publish::No;
        }
        match name {
            "pause" => {
                self.paused = data.as_bool().unwrap_or(false);
                if matches!(self.state.status, Status::Playing | Status::Paused) {
                    self.state.status = self.playing_status();
                }
                Publish::Now
            }
            "time-pos" => {
                let Some(pos) = data.as_f64() else {
                    return Publish::No;
                };
                self.state.position = pos.max(0.0);
                if self.state.status == Status::Loading {
                    self.state.status = self.playing_status();
                    return Publish::Now;
                }
                Publish::Tick
            }
            "duration" => {
                self.state.duration = data.as_f64().unwrap_or(0.0).max(0.0);
                Publish::Now
            }
            "media-title" => {
                self.state.title = data.as_str().map(str::to_owned);
                Publish::Now
            }
            "hwdec-current" => {
                self.state.hwdec_current = data.as_str().map(str::to_owned);
                Publish::Now
            }
            "paused-for-cache" => {
                self.state.buffering = data.as_bool().unwrap_or(false);
                Publish::Now
            }
            "eof-reached" => {
                if data.as_bool() == Some(true) {
                    self.state.status = Status::Ended;
                    return Publish::Now;
                }
                Publish::No
            }
            "idle-active" => {
                self.idle = data.as_bool().unwrap_or(false);
                Publish::No
            }
            "chapter-list" => {
                self.state.chapters = parse_chapters(data);
                Publish::Now
            }
            "track-list" => {
                let tracks = parse_tracks(data);
                self.state.audio_tracks = tracks
                    .iter()
                    .filter(|t| t.kind == "audio")
                    .cloned()
                    .collect();
                self.state.subtitle_tracks =
                    tracks.into_iter().filter(|t| t.kind == "sub").collect();
                Publish::Now
            }
            _ => Publish::No,
        }
    }
}

pub fn parse_chapters(data: &Value) -> Vec<Chapter> {
    let Some(list) = data.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|c| {
            Some(Chapter {
                title: c.get("title").and_then(Value::as_str)?.to_owned(),
                time: c.get("time")?.as_f64()?,
            })
        })
        .collect()
}

pub fn parse_tracks(data: &Value) -> Vec<Track> {
    let Some(list) = data.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|t| {
            let text = |k: &str| t.get(k).and_then(Value::as_str).map(str::to_owned);
            Some(Track {
                id: t.get("id")?.as_i64()?,
                kind: text("type")?,
                title: text("title"),
                lang: text("lang"),
                codec: text("codec"),
                selected: t.get("selected").and_then(Value::as_bool).unwrap_or(false),
                external: t.get("external").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn prop(name: &str, data: Value) -> Incoming {
        Incoming::Property {
            name: name.into(),
            data,
        }
    }

    // rk-test: pure
    #[test]
    fn stale_messages_of_the_previous_file_are_dropped() {
        let mut r = Reducer::default();
        let s1 = r.begin();
        r.apply(&Incoming::StartFile);
        r.apply(&prop("time-pos", json!(100.0)));
        assert_eq!(r.state.status, Status::Playing);

        let s2 = r.begin();
        assert!(s2 > s1);
        // The end of the old file arrives after the new load was sent.
        assert_eq!(
            r.apply(&Incoming::EndFile {
                reason: "stop".into(),
                error: None
            }),
            Publish::No
        );
        assert_eq!(r.apply(&prop("time-pos", json!(101.0))), Publish::No);
        assert_eq!(r.state.status, Status::Loading);
        assert_eq!(r.state.position, 0.0);

        r.apply(&Incoming::StartFile);
        r.apply(&prop("time-pos", json!(0.5)));
        assert_eq!(r.state.status, Status::Playing);
        assert_eq!(r.state.session, s2);
    }

    // rk-test: pure
    #[test]
    fn position_ticks_are_throttleable_and_pause_is_immediate() {
        let mut r = Reducer::default();
        r.begin();
        r.apply(&Incoming::StartFile);
        assert_eq!(r.apply(&prop("time-pos", json!(1.0))), Publish::Now);
        assert_eq!(r.apply(&prop("time-pos", json!(1.25))), Publish::Tick);
        assert_eq!(r.apply(&prop("pause", json!(true))), Publish::Now);
        assert_eq!(r.state.status, Status::Paused);
        assert_eq!(r.apply(&prop("pause", json!(false))), Publish::Now);
        assert_eq!(r.state.status, Status::Playing);
    }

    // rk-test: pure
    #[test]
    fn end_and_errors() {
        let mut r = Reducer::default();
        r.begin();
        r.apply(&Incoming::StartFile);
        r.apply(&Incoming::EndFile {
            reason: "error".into(),
            error: Some("x".into()),
        });
        assert_eq!(r.state.status, Status::Error);
        assert_eq!(r.state.error.as_deref(), Some("load_failed"));

        r.begin();
        r.apply(&Incoming::StartFile);
        r.apply(&Incoming::EndFile {
            reason: "eof".into(),
            error: None,
        });
        assert_eq!(r.state.status, Status::Ended);
        r.apply(&Incoming::Shutdown);
        assert_eq!(r.state.error.as_deref(), Some("helper_exited"));
    }

    // rk-test: pure
    #[test]
    fn tracks_are_split_by_kind() {
        let mut r = Reducer::default();
        r.begin();
        r.apply(&Incoming::StartFile);
        r.apply(&prop(
            "track-list",
            json!([
                {"id":1,"type":"video","codec":"hevc","selected":true},
                {"id":1,"type":"audio","lang":"eng","codec":"dts","selected":true},
                {"id":2,"type":"audio","lang":"jpn","title":"Original"},
                {"id":1,"type":"sub","lang":"eng","codec":"hdmv_pgs_subtitle","external":false},
                {"type":"sub"}
            ]),
        ));
        assert_eq!(r.state.audio_tracks.len(), 2);
        assert_eq!(r.state.subtitle_tracks.len(), 1);
        assert!(r.state.audio_tracks[0].selected);
        assert_eq!(r.state.audio_tracks[1].title.as_deref(), Some("Original"));
    }

    // rk-test: pure
    #[test]
    fn chapters_belong_to_one_file() {
        let mut r = Reducer::default();
        r.begin();
        r.apply(&Incoming::StartFile);
        r.apply(&prop(
            "chapter-list",
            json!([{"title": "Intro", "time": 61.5}, {"time": 90.0}]),
        ));
        assert_eq!(r.state.chapters.len(), 1);
        assert_eq!(r.state.chapters[0].time, 61.5);
        r.begin();
        assert!(r.state.chapters.is_empty());
    }

    // rk-test: pure
    #[test]
    fn input_in_the_picture_reaches_the_host() {
        let mut r = Reducer::default();
        let at = |x: i64, hover: bool| prop("mouse-pos", json!({"x": x, "y": 5, "hover": hover}));
        assert_eq!(r.apply(&at(1, true)), Publish::No);
        assert_eq!(r.apply(&at(1, true)), Publish::No);
        assert_eq!(r.apply(&at(2, true)), Publish::Tick);
        assert_eq!(r.apply(&at(2, false)), Publish::No);
        assert_eq!(r.apply(&Incoming::Input("n".into())), Publish::Now);
        assert_eq!((r.state.input.as_str(), r.state.input_count), ("n", 2));
        r.begin();
        assert_eq!(r.state.input_count, 2);
    }

    // rk-test: pure
    #[test]
    fn volume_survives_a_new_session() {
        let mut r = Reducer::default();
        r.apply(&prop("volume", json!(40.0)));
        r.begin();
        assert_eq!(r.state.volume, 40.0);
    }

    // rk-test: pure
    #[test]
    fn serialises_camel_case() {
        let v = serde_json::to_value(PlayerState::default()).unwrap();
        assert_eq!(v["status"], "idle");
        assert!(v.get("audioTracks").is_some());
        assert!(v.get("hwdecCurrent").is_some());
    }
}
