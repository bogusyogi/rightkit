//! The error of a handler that refuses either with a bare status or with a status and a JSON body.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::Value;

/// A refused request. The response is boxed: it is large (clippy result_large_err).
#[derive(Debug)]
pub(crate) struct Refused(Box<Response>);

impl From<StatusCode> for Refused {
    fn from(status: StatusCode) -> Self {
        Self(Box::new(status.into_response()))
    }
}

impl From<(StatusCode, Json<Value>)> for Refused {
    fn from(refusal: (StatusCode, Json<Value>)) -> Self {
        Self(Box::new(refusal.into_response()))
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        *self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_refusal_keeps_its_status_and_its_body() {
        let bare = Refused::from(StatusCode::CONFLICT).into_response();
        assert_eq!(bare.status(), StatusCode::CONFLICT);
        let bytes = axum::body::to_bytes(bare.into_body(), 1024).await.unwrap();
        assert!(bytes.is_empty());

        let reason = serde_json::json!({"error": {"code": "invalid_model"}});
        let named = Refused::from((StatusCode::BAD_REQUEST, Json(reason.clone()))).into_response();
        assert_eq!(named.status(), StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(named.into_body(), 1024).await.unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), reason);
    }
}
