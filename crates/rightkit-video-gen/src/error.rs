use rightkit_media_gen_client as mgc;
use rightkit_video_project::ProjectError;

/// A failure with the code a host puts on its wire: see [`Error::code`].
#[derive(Debug)]
pub enum Error {
    Project(ProjectError),
    Client(mgc::Error),
    Failed { code: String, message: String },
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self::Failed {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn bad(message: impl Into<String>) -> Self {
        Self::new("bad_input", message)
    }

    /// `engine_id` prefixes the codes that are about the generation engine itself.
    pub fn code(&self, engine_id: &str) -> String {
        match self {
            Self::Project(e) => e.code().into(),
            Self::Client(e) => e.wire_code(engine_id),
            Self::Failed { code, .. } => code.clone(),
        }
    }

    /// This failure as it goes on a host's wire.
    pub fn wire(&self, engine_id: &str) -> WireError {
        WireError {
            code: self.code(engine_id),
            message: self.to_string(),
        }
    }
}

/// A failure as a host's wire carries it: the code and the message.
#[derive(Debug, Clone)]
pub struct WireError {
    pub code: String,
    pub message: String,
}

impl WireError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn code(&self) -> &str {
        &self.code
    }
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WireError {}

impl From<ProjectError> for WireError {
    fn from(e: ProjectError) -> Self {
        Self::new(e.code(), e.to_string())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Project(e) => std::fmt::Display::fmt(e, f),
            Self::Client(e) => std::fmt::Display::fmt(e, f),
            Self::Failed { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

impl From<ProjectError> for Error {
    fn from(e: ProjectError) -> Self {
        Self::Project(e)
    }
}

impl From<mgc::Error> for Error {
    fn from(e: mgc::Error) -> Self {
        Self::Client(e)
    }
}
