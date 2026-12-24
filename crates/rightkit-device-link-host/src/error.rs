//! The host's one error and every conversion into and out of it.

use rightkit_daemon::ServiceError;
use rightkit_job_queue::JobError;
use rightkit_mesh::devicelink::LinkError;
use rightkit_mesh::devicelink::circle_inbound::InboundError;
use rightkit_mesh::devicelink::host_support::{channel_message, channel_reason, link_code};
use rightkit_mesh::devicelink::link_inbound::RequestError;
use rightkit_mesh::devicelink::phone_service::PhoneError;
use rightkit_mesh::devicelink::transport::ChannelError;
use rightkit_mesh::link_call::Refused;
use rightkit_mesh::relay_enrol::EnrolRefusal;
use serde_json::Value;

/// What the host answers a caller: a stable code, one sentence and whether to try again.
#[derive(Debug, Clone)]
pub struct HostError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

impl HostError {
    pub fn new(code: &str, message: impl Into<String>) -> HostError {
        HostError {
            code: code.to_string(),
            message: message.into(),
            retryable: false,
        }
    }

    pub fn retry(code: &str, message: impl Into<String>) -> HostError {
        HostError {
            retryable: true,
            ..HostError::new(code, message)
        }
    }

    pub fn params(message: impl Into<String>) -> HostError {
        HostError::new("invalid_params", message)
    }
}

impl From<HostError> for ServiceError {
    fn from(e: HostError) -> ServiceError {
        if e.retryable {
            ServiceError::retryable(e.code, e.message)
        } else {
            ServiceError::new(e.code, e.message)
        }
    }
}

impl From<HostError> for JobError {
    fn from(e: HostError) -> JobError {
        JobError::new(e.code.as_str(), e.message)
    }
}

impl From<LinkError> for HostError {
    fn from(error: LinkError) -> HostError {
        let (code, retryable) = link_code(&error);
        HostError {
            code: code.to_string(),
            message: error.to_string(),
            retryable,
        }
    }
}

impl From<InboundError> for HostError {
    fn from(error: InboundError) -> HostError {
        match error {
            InboundError::Link(error) => HostError::from(error),
            InboundError::BadParams(message) => HostError::params(message),
            InboundError::Malformed(message) => HostError::new("malformed", message),
        }
    }
}

impl From<RequestError> for HostError {
    fn from(error: RequestError) -> HostError {
        match error {
            RequestError::Link(error) => HostError::from(error),
            RequestError::BadParams(message) => HostError::params(message),
            RequestError::Refused {
                code,
                message,
                retryable,
            } => HostError {
                code,
                message,
                retryable,
            },
        }
    }
}

pub(crate) fn channel_error(error: &ChannelError) -> HostError {
    HostError::new(channel_reason(error), channel_message(error))
}

impl From<PhoneError> for HostError {
    fn from(error: PhoneError) -> HostError {
        HostError {
            code: error.code,
            message: error.message,
            retryable: error.retryable,
        }
    }
}

pub(crate) fn str_param<'a>(params: &'a Value, key: &str) -> Result<&'a str, HostError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or_else(|| HostError::params(format!("missing param `{key}`")))
}

impl From<EnrolRefusal> for HostError {
    fn from(refusal: EnrolRefusal) -> HostError {
        match refusal {
            EnrolRefusal::NoSlot => HostError::new(
                "forbidden",
                "no open guest link on this computer names this key",
            ),
            EnrolRefusal::Nonce(error) => HostError::from(error),
            EnrolRefusal::Send(detail) => HostError::retry("request_failed", detail),
            EnrolRefusal::NoRequest => HostError::params("no enrolment request"),
            EnrolRefusal::OtherLink => {
                HostError::new("forbidden", "the enrolment names another guest link")
            }
            EnrolRefusal::BadProof => {
                HostError::new("forbidden", "the guest's key proof does not verify")
            }
            EnrolRefusal::Ended => HostError::new("expired", "the guest link has ended"),
            EnrolRefusal::OtherKey => HostError::new(
                "conflict",
                "another key already enrolled for this guest link",
            ),
        }
    }
}

impl From<Refused> for HostError {
    fn from(refused: Refused) -> HostError {
        HostError {
            code: refused.code,
            message: refused.message,
            retryable: refused.retryable,
        }
    }
}
