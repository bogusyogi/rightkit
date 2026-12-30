//! Proof that the owner is here, before anything gives an agent more than it had: approving a request, pairing an
//! agent. A click in an unlocked window is not proof (S13).
//!
//! [`SystemOwnerCheck`] asks the OS (Touch ID, Windows Hello). Where there is no such prompt, or when the window
//! sends the master password, the password is checked by a function the host supplies; without one the approval is
//! refused. The host may replace the whole check.

use std::sync::Arc;

use rightkit_credentials::os_auth::{self, OsAuthError, Request};

/// What is kept with a grant about how the owner agreed to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    /// `os_presence`, `password`, or a name of the host's own check.
    pub method: String,
    /// A signature over the statement's SHA-256, when the check's key can make one.
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerRefusal {
    /// The owner cancelled or did not pass the check.
    Refused,
    /// This system has no prompt: send the master password.
    PasswordNeeded,
    PasswordWrong,
    /// Nothing here can check the owner.
    Unavailable,
}

impl OwnerRefusal {
    pub fn code(self) -> &'static str {
        match self {
            OwnerRefusal::Refused => "owner_refused",
            OwnerRefusal::PasswordNeeded => "password_needed",
            OwnerRefusal::PasswordWrong => "password_wrong",
            OwnerRefusal::Unavailable => "owner_check_unavailable",
        }
    }
}

pub trait OwnerCheck: Send + Sync {
    /// Blocks until the owner answers. Called with no lock held. `reason` is what the prompt shows: plain text, at
    /// most 200 bytes. `statement` is the SHA-256 (hex) of exactly what is being approved.
    fn confirm(
        &self,
        reason: &str,
        statement: &str,
        password: Option<&str>,
    ) -> Result<Approval, OwnerRefusal>;
}

/// Whether this is the vault's master password. Called with no lock held.
pub type PasswordCheck = Arc<dyn Fn(&str) -> bool + Send + Sync>;

#[derive(Clone, Default)]
pub struct SystemOwnerCheck {
    password: Option<PasswordCheck>,
}

impl SystemOwnerCheck {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_password(check: PasswordCheck) -> Self {
        SystemOwnerCheck {
            password: Some(check),
        }
    }
}

impl OwnerCheck for SystemOwnerCheck {
    fn confirm(
        &self,
        reason: &str,
        _statement: &str,
        password: Option<&str>,
    ) -> Result<Approval, OwnerRefusal> {
        let approved = |method: &str| Approval {
            method: method.to_string(),
            signature: None,
        };
        if let Some(password) = password {
            let check = self.password.as_ref().ok_or(OwnerRefusal::Unavailable)?;
            return if check(password) {
                Ok(approved("password"))
            } else {
                Err(OwnerRefusal::PasswordWrong)
            };
        }
        match os_auth::authenticate(&Request::new(reason)) {
            Ok(_) => Ok(approved("os_presence")),
            Err(
                OsAuthError::Unsupported
                | OsAuthError::Unavailable
                | OsAuthError::NotEnrolled
                | OsAuthError::DisabledByPolicy,
            ) => Err(if self.password.is_some() {
                OwnerRefusal::PasswordNeeded
            } else {
                OwnerRefusal::Unavailable
            }),
            Err(_) => Err(OwnerRefusal::Refused),
        }
    }
}
