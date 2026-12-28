use crate::{Config, Error, Event, Input, Monitor};

/// Lists nothing off Windows.
pub fn monitors() -> Result<Vec<Monitor>, Error> {
    Err(Error::Unsupported)
}

/// Cannot be constructed off Windows.
pub struct Session(std::convert::Infallible);

impl Session {
    pub fn start(
        _config: Config,
        _sink: impl FnMut(Event) + Send + 'static,
    ) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    pub fn set_control(&self, _enabled: bool) {
        match self.0 {}
    }

    pub fn input(&self, _generation: u32, _input: Input) -> Result<(), Error> {
        match self.0 {}
    }

    pub fn request_keyframe(&self) {
        match self.0 {}
    }

    pub fn set_bitrate(&self, _bitrate_bps: u32) {
        match self.0 {}
    }

    pub fn stop(self) {
        match self.0 {}
    }
}

/// Cannot be constructed off Windows.
pub struct Banner(std::convert::Infallible);

impl Banner {
    pub fn show(
        _text: String,
        _buttons: Vec<String>,
        _press: impl Fn(usize) + Send + 'static,
    ) -> Option<Self> {
        None
    }
}
