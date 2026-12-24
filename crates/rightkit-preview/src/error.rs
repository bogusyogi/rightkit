//! The error a preview command returns: a stable code and a message.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreviewError {
    pub code: String,
    pub message: String,
}

impl PreviewError {
    /// The person did not give these paths to the page.
    pub(crate) fn refused(paths: &str) -> Self {
        Self {
            code: "not_allowed".to_string(),
            message: format!("media access refused: {paths}"),
        }
    }
}

impl std::fmt::Display for PreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for PreviewError {}

pub(crate) fn internal(error: impl std::fmt::Display) -> PreviewError {
    PreviewError {
        code: "internal".to_string(),
        message: error.to_string(),
    }
}

pub(crate) fn bad(error: impl std::fmt::Display) -> PreviewError {
    PreviewError {
        code: "bad_input".to_string(),
        message: error.to_string(),
    }
}
