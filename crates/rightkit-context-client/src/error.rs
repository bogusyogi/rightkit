//! Errors from the resident endpoint client.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    /// No resident answered within the connect budget. The caller runs the
    /// request in process. Nothing was sent, so this is always safe to fall
    /// back from, including for writes.
    NotRunning {
        reason: String,
    },
    /// The resident was reached but the request outcome is unknown (the
    /// deadline passed or the connection dropped). A write may have run, so
    /// the caller must not replay it in process.
    Timeout {
        message: String,
    },
    Transport {
        message: String,
    },
    /// The resident answered `ok: false`.
    Refused {
        code: String,
        message: String,
        retryable: bool,
    },
    /// The answer was not a well-formed `{v:1, ok, data|error}`.
    Protocol {
        message: String,
    },
}

impl ClientError {
    pub fn code(&self) -> &str {
        match self {
            Self::NotRunning { .. } => "not_running",
            Self::Timeout { .. } => "deadline_exceeded",
            Self::Transport { .. } => "transport_failed",
            Self::Refused { code, .. } => code,
            Self::Protocol { .. } => "protocol_error",
        }
    }

    /// The text of the resident or the transport alone, without this client's own prefix or the
    /// daemon's error code.
    pub fn message(&self) -> &str {
        match self {
            Self::NotRunning { reason } => reason,
            Self::Transport { message } => message
                .split_once(": ")
                .map_or(message.as_str(), |(_code, text)| text),
            Self::Timeout { message }
            | Self::Refused { message, .. }
            | Self::Protocol { message } => message,
        }
    }

    pub fn is_not_running(&self) -> bool {
        matches!(self, Self::NotRunning { .. })
    }

    /// Whether the request certainly never reached a resident (R22, rightkit#2103). Only
    /// [`ClientError::NotRunning`] says so: it is raised before a byte of the request is
    /// written. Every other error is raised after the endpoint was connected.
    pub fn certainly_not_sent(&self) -> bool {
        self.is_not_running()
    }

    /// Whether the caller may run the same request in process against the stores (the
    /// same-store path). A request that was certainly not sent may, read or write. After that
    /// only a read may: repeating a read is safe, and whether an answered refusal of a read is
    /// final is the caller's own rule. A write that may have been sent is never repeated.
    pub fn may_run_in_process(&self, write: bool) -> bool {
        self.certainly_not_sent() || !write
    }

    /// Whether a write's outcome is unknown after this error: it may have been applied, so it
    /// is reported as uncertain and settled by a read-back, never replayed
    /// (`docs/SERVICE-HOSTING.md` rule 4). A refusal is a known outcome: nothing was written.
    pub fn write_outcome_unknown(&self) -> bool {
        matches!(
            self,
            Self::Timeout { .. } | Self::Transport { .. } | Self::Protocol { .. }
        )
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning { reason } => write!(f, "membrane resident not running: {reason}"),
            Self::Timeout { message } => {
                write!(f, "membrane resident deadline exceeded: {message}")
            }
            Self::Transport { message } => {
                write!(f, "membrane resident transport failed: {message}")
            }
            Self::Refused { code, message, .. } => {
                write!(f, "membrane resident refused ({code}): {message}")
            }
            Self::Protocol { message } => write!(f, "membrane resident protocol error: {message}"),
        }
    }
}

impl std::error::Error for ClientError {}

#[cfg(test)]
mod tests {
    use super::ClientError;

    fn all() -> Vec<ClientError> {
        vec![
            ClientError::NotRunning {
                reason: "no record".into(),
            },
            ClientError::Timeout {
                message: "deadline".into(),
            },
            ClientError::Transport {
                message: "closed".into(),
            },
            ClientError::Refused {
                code: "busy".into(),
                message: "busy".into(),
                retryable: true,
            },
            ClientError::Protocol {
                message: "bad frame".into(),
            },
        ]
    }

    #[test]
    fn only_a_request_that_was_never_sent_may_repeat_a_write() {
        for error in all() {
            assert_eq!(
                error.may_run_in_process(true),
                error.certainly_not_sent(),
                "{error}"
            );
            assert_eq!(error.certainly_not_sent(), error.is_not_running());
        }
    }

    #[test]
    fn a_read_may_always_take_the_same_store_path() {
        for error in all() {
            assert!(error.may_run_in_process(false), "{error}");
        }
    }

    #[test]
    fn an_unanswered_write_is_uncertain_and_a_refused_one_is_not() {
        let unknown: Vec<bool> = all()
            .iter()
            .map(ClientError::write_outcome_unknown)
            .collect();
        assert_eq!(unknown, vec![false, true, true, false, true]);
        // An uncertain write never takes the same-store path, whatever a refusal's own
        // `retryable` says.
        for error in all() {
            assert!(!(error.write_outcome_unknown() && error.may_run_in_process(true)));
        }
    }

    #[test]
    fn each_variant_has_its_code_and_message() {
        let cases = [
            (
                ClientError::NotRunning { reason: "r".into() },
                "not_running",
                "membrane resident not running: r",
            ),
            (
                ClientError::Timeout {
                    message: "t".into(),
                },
                "deadline_exceeded",
                "membrane resident deadline exceeded: t",
            ),
            (
                ClientError::Transport {
                    message: "x".into(),
                },
                "transport_failed",
                "membrane resident transport failed: x",
            ),
            (
                ClientError::Refused {
                    code: "busy".into(),
                    message: "later".into(),
                    retryable: true,
                },
                "busy",
                "membrane resident refused (busy): later",
            ),
            (
                ClientError::Protocol {
                    message: "p".into(),
                },
                "protocol_error",
                "membrane resident protocol error: p",
            ),
        ];
        for (error, code, text) in cases {
            assert_eq!(error.code(), code);
            assert_eq!(error.to_string(), text);
            assert_eq!(error.is_not_running(), code == "not_running");
        }
    }
}
