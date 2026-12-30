//! What a host needs for its two alias methods (`vault.alias.providers` and `vault.alias.create`), so it only wires:
//! it finds the owner's key for the provider, takes the owner's approval and passes both here.
//!
//! An alias is saved with a login as the login's username plus the two plain fields in [`Created::fields`], which is
//! what a later removal reads back through [`alias_id`].

use crate::alias::{Alias, AliasId, CreateRequest, OwnerApproval, Provider};
use crate::error::AliasError;
use crate::ops::create;
use crate::token::Token;
use crate::transport::Transport;

/// The login field naming the provider that holds the alias ([`Provider::id`]).
pub const PROVIDER_FIELD: &str = "alias_provider";
/// The login field holding the provider's id for the alias.
pub const ID_FIELD: &str = "alias_id";

impl Provider {
    /// Every provider, in the order a surface lists them.
    pub const ALL: [Provider; 3] = [Provider::SimpleLogin, Provider::AddyIo, Provider::Fastmail];

    /// The stable id used in requests and stored fields.
    pub fn id(self) -> &'static str {
        match self {
            Provider::SimpleLogin => "simplelogin",
            Provider::AddyIo => "addyio",
            Provider::Fastmail => "fastmail",
        }
    }

    /// The provider with that [`Provider::id`].
    pub fn from_id(id: &str) -> Option<Provider> {
        Provider::ALL.into_iter().find(|p| p.id() == id)
    }
}

/// A new alias and what to store with the login that uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub alias: Alias,
}

impl Created {
    /// The plain fields of the login item. The address is the login's username.
    pub fn fields(&self) -> [(&'static str, &str); 2] {
        [
            (PROVIDER_FIELD, self.alias.provider.id()),
            (ID_FIELD, self.alias.id.as_str()),
        ]
    }
}

/// The site name of an origin such as `https://shop.example.com:8443`. An IP address or a single label has none.
fn site_of(origin: &str) -> Result<&str, AliasError> {
    let rest = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .unwrap_or(origin);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.contains('@') {
        return Err(AliasError::InvalidDomain);
    }
    Ok(host.split(':').next().unwrap_or(""))
}

/// Creates an alias for the login at `origin`. The note names the site; it is what the owner sees at the provider.
/// Nothing is sent when the origin has no site name.
pub fn create_for_login<T: Transport + ?Sized>(
    transport: &T,
    provider: Provider,
    token: &Token,
    origin: &str,
    approval: OwnerApproval,
) -> Result<Created, AliasError> {
    let site = site_of(origin)?;
    let mut note = format!("Login for {site}");
    note.retain(|c| c.is_ascii_graphic() || c == ' ');
    note.truncate(200);
    let request = CreateRequest {
        for_domain: site.to_string(),
        note,
    };
    let alias = create(transport, provider, token, &request, approval)?;
    Ok(Created { alias })
}

/// The alias a stored login holds, from its provider and id fields; `None` when it has none or they do not agree.
pub fn alias_id(provider_field: &str, id_field: &str) -> Option<AliasId> {
    AliasId::parse(Provider::from_id(provider_field)?, id_field).ok()
}
