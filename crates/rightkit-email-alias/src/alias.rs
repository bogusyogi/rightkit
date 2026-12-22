//! The types an alias call takes and returns, and the checks on the values that go into a call.

use crate::error::AliasError;

/// The three providers. Each has one fixed host and fixed paths; nothing else is ever called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    /// SimpleLogin, host `app.simplelogin.io`.
    SimpleLogin,
    /// Addy.io, host `app.addy.io`.
    AddyIo,
    /// Fastmail masked email, host `api.fastmail.com`.
    Fastmail,
}

impl Provider {
    /// The one host this provider's calls go to.
    pub fn host(self) -> &'static str {
        match self {
            Provider::SimpleLogin => "app.simplelogin.io",
            Provider::AddyIo => "app.addy.io",
            Provider::Fastmail => "api.fastmail.com",
        }
    }

    /// The provider's display name.
    pub fn name(self) -> &'static str {
        match self {
            Provider::SimpleLogin => "SimpleLogin",
            Provider::AddyIo => "Addy.io",
            Provider::Fastmail => "Fastmail",
        }
    }
}

/// An alias a provider created. The address is not secret; the id is what a later remove names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alias {
    /// The provider that holds the alias.
    pub provider: Provider,
    /// The provider's id for the alias, checked for that provider's shape.
    pub id: AliasId,
    /// The alias address, checked as a plain address.
    pub address: String,
    /// Whether the provider reports the alias as forwarding mail.
    pub enabled: bool,
}

/// A provider's id for an alias, checked for that provider's shape and bound to the provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasId {
    provider: Provider,
    value: String,
}

impl AliasId {
    /// Parse an id for `provider`. SimpleLogin: decimal digits, no leading zero, at most 18.
    /// Addy.io: a UUID in 8-4-4-4-12 hexadecimal. Fastmail: 1 to 255 ASCII letters, digits, `-`
    /// or `_`.
    pub fn parse(provider: Provider, raw: &str) -> Result<Self, AliasError> {
        if valid_id(provider, raw) {
            Ok(AliasId {
                provider,
                value: raw.to_string(),
            })
        } else {
            Err(AliasError::InvalidAliasId)
        }
    }

    /// The provider this id belongs to.
    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// The id text, as the provider writes it.
    pub fn as_str(&self) -> &str {
        &self.value
    }
}

/// What the caller asks for. Both fields are checked before any call is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateRequest {
    /// The site the alias is for, a plain DNS name such as `shop.example.com`. Sent to SimpleLogin
    /// and Fastmail. Addy.io has no field for it, so it is checked but not sent there.
    pub for_domain: String,
    /// A short note of at most 200 bytes: printable ASCII or space, and empty is allowed.
    pub note: String,
}

/// Permission for one alias change. Only the host's owner path constructs it, after the owner has
/// approved that change in the owner's own UI. It has no `Clone`, `Default`, `Serialize` or
/// `Deserialize`, and no agent-facing route may call [`OwnerApproval::granted_by_owner`].
#[derive(Debug, PartialEq, Eq)]
pub struct OwnerApproval {
    _owner_path_only: (),
}

impl OwnerApproval {
    /// Record the owner's approval of one change. Called by the host's owner path only; an agent
    /// has no route to it. Each approval is consumed by one call to [`crate::create`] or
    /// [`crate::remove`].
    pub fn granted_by_owner() -> Self {
        OwnerApproval {
            _owner_path_only: (),
        }
    }
}

fn valid_id(provider: Provider, raw: &str) -> bool {
    match provider {
        Provider::SimpleLogin => {
            !raw.is_empty()
                && raw.len() <= 18
                && !raw.starts_with('0')
                && raw.bytes().all(|b| b.is_ascii_digit())
        }
        Provider::AddyIo => uuid_shape(raw),
        Provider::Fastmail => (1..=255).contains(&raw.len()) && raw.bytes().all(is_plain_id_byte),
    }
}

fn uuid_shape(raw: &str) -> bool {
    raw.len() == 36
        && raw.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// ASCII letters, digits, `-` and `_`: the characters a JMAP id or account id may use here.
pub(crate) fn is_plain_id_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

/// Check a site domain and return it in lowercase. Two or more labels; each label is 1 to 63
/// characters of letters, digits and inner hyphens; the whole is 4 to 253 characters; the last
/// label holds a letter, so a dotted IP address is refused.
pub(crate) fn check_domain(raw: &str) -> Result<String, AliasError> {
    let lower = raw.to_ascii_lowercase();
    if !(4..=253).contains(&lower.len()) {
        return Err(AliasError::InvalidDomain);
    }
    let labels: Vec<&str> = lower.split('.').collect();
    if labels.len() < 2 || !labels.iter().all(|label| label_ok(label)) {
        return Err(AliasError::InvalidDomain);
    }
    let last_has_letter = labels
        .last()
        .is_some_and(|label| label.bytes().any(|b| b.is_ascii_lowercase()));
    if last_has_letter {
        Ok(lower)
    } else {
        Err(AliasError::InvalidDomain)
    }
}

fn label_ok(label: &str) -> bool {
    let bytes = label.as_bytes();
    let edges_ok = match (bytes.first(), bytes.last()) {
        (Some(first), Some(last)) => *first != b'-' && *last != b'-',
        _ => false,
    };
    (1..=63).contains(&bytes.len())
        && edges_ok
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Check a note: at most 200 bytes, each one printable ASCII or a space.
pub(crate) fn check_note(raw: &str) -> Result<String, AliasError> {
    if raw.len() <= 200 && raw.bytes().all(|b| b == b' ' || b.is_ascii_graphic()) {
        Ok(raw.to_string())
    } else {
        Err(AliasError::InvalidNote)
    }
}

/// Check an address that a provider reply carries: `local@domain`, a local part of letters,
/// digits and `._+-` up to 64 bytes, a domain that passes [`check_domain`], 254 bytes at most.
pub(crate) fn check_address(raw: &str) -> Result<String, AliasError> {
    let refused = AliasError::ResponseRejected("the reply carried an address that is not valid");
    let Some((local, domain)) = raw.rsplit_once('@') else {
        return Err(refused);
    };
    let local_ok = (1..=64).contains(&local.len())
        && local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b));
    if raw.len() <= 254 && local_ok && check_domain(domain).is_ok() {
        Ok(raw.to_string())
    } else {
        Err(refused)
    }
}
