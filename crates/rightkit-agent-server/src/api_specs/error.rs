use super::*;

#[derive(Debug)]
pub(super) struct SpecError {
    pub(super) status: StatusCode,
    pub(super) message: String,
}

impl SpecError {
    pub(super) fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    pub(super) fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }

    pub(super) fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }

    pub(super) fn internal_error(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }
}

pub(super) fn enforce_spec_trusted_source_authority(headers: &HeaderMap) -> Result<(), SpecError> {
    enforce_trusted_source_authority(headers).map_err(|status| SpecError {
        status,
        message: "source is not authorized for spec control-plane mutations".to_string(),
    })
}

impl IntoResponse for SpecError {
    fn into_response(self) -> axum::response::Response {
        let body = serde_json::json!({ "error": self.message });
        (self.status, Json(body)).into_response()
    }
}
