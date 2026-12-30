//! The workload credential: what the owner lets one enrolled machine do, signed by the owner's issuer key.
//!
//! ```text
//! SignedCredential = Signed { format: "rightpass-workload-credential/1", body: <Body as JSON text>, ... }
//! Body             = { id (the revocation id), label, workload (its device id) and keys, issuer (device id),
//!                      issued_at, expires_at, offline_grace_secs,
//!                      principals: [ { name, harness, executable, user?, aliases: [ { alias, connector, share,
//!                                      secret_field } ], grants: [ { alias, operation, uses } ], oidc? } ],
//!                      shares: [ { id, sealed_sha256 } ] }
//! ```
//!
//! * A principal is one agent program on the machine. The broker pairs it to its executable (and user) exactly as the
//!   desktop pairs a local agent, so the OS, not the agent, says who is asking.
//! * An alias is a name the agent may use for a connector and one shared secret. The agent never names the secret.
//! * A grant is a standing permission for one typed action on one alias. The broker renews it for as long as the
//!   credential is valid; `uses` is the budget of each renewal. Nothing outside the grants runs without an approval, and no
//!   approval can be given on the machine.
//! * With `oidc`, the agent must also present the token its job's platform signed ([`crate::oidc`]). A broker from before
//!   that field refuses the whole credential, because unknown fields are refused: it never runs the agent without the check.
//! * A share is one secret the owner sealed to the workload's key. `sealed_sha256` is the hash of that sealed blob, so the
//!   signature covers exactly the blobs that belong to this credential.
//!
//! The credential carries no key of the owner's vault, and nothing it names can be turned into one.
use serde::{Deserialize, Serialize};

use crate::oidc::OidcSpec;
use crate::signed::Signed;
use crate::text::{hex_array, hex_decode, is_display_name, is_ident};
use rightkit_vault_sync::DeviceKeys;
use rightkit_vault_sync::KemKey;

/// The `format` of a signed credential.
pub const CREDENTIAL_FORMAT: &str = "rightpass-workload-credential/1";

/// The longest a credential may live. Expiry is the one bound no network failure can remove, so it is short by design.
pub const MAX_VALIDITY_SECS: u64 = 90 * 24 * 60 * 60;
/// The longest offline grace the owner may give.
pub const MAX_GRACE_SECS: u64 = 24 * 60 * 60;
/// The grace when the owner picks none.
pub const DEFAULT_GRACE_SECS: u64 = 60 * 60;
/// How far into the future an `issued_at` may be before the machine's clock is suspected.
pub const CLOCK_SKEW_SECS: u64 = 300;

pub const MAX_PRINCIPALS: usize = 8;
pub const MAX_ALIASES: usize = 16;
pub const MAX_GRANTS: usize = 16;
pub const MAX_SHARES: usize = 256;
/// The most server programs one machine serves, and the most keys one of them may be given.
pub const MAX_PROGRAMS: usize = 32;
pub const MAX_KEYS: usize = 128;
/// The agent module's own cap on one grant's budget.
pub const MAX_USES: u32 = 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantSpec {
    pub alias: String,
    /// A connector action name such as `pr.list`.
    pub operation: String,
    /// The budget of each renewal of this grant.
    pub uses: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AliasSpec {
    pub alias: String,
    pub connector: String,
    /// The id of the [`ShareSpec`] that holds the secret.
    pub share: String,
    /// The name of the secret field, as the share carries it.
    pub secret_field: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrincipalSpec {
    pub name: String,
    pub harness: String,
    /// The absolute path of the program the OS must identify on the other end of the connection.
    pub executable: String,
    pub user: Option<String>,
    pub aliases: Vec<AliasSpec>,
    pub grants: Vec<GrantSpec>,
    /// The job the agent must prove it belongs to, if the owner asked for that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oidc: Option<OidcSpec>,
}

/// One key a server program may read: the name the program asks for, and the share that holds the value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeySpec {
    pub name: String,
    pub share: String,
}

/// A server program that receives its own keys in memory (not an agent: it is given the values). It reads the keys named
/// here and no others, and only as the operating system user named here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramSpec {
    pub name: String,
    /// The system user the program runs as: a user name or a numeric id.
    pub user: String,
    /// The systemd unit that may be handed these keys through `LoadCredential=`, such as `shop.service`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub keys: Vec<KeySpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareSpec {
    pub id: String,
    /// SHA-256 of the sealed blob, lower-case hex.
    pub sealed_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Body {
    /// The revocation id: `wl_` and 32 hex characters. The owner's revocation list names credentials by it.
    pub id: String,
    /// The owner's name for the machine.
    pub label: String,
    /// The workload's device id (derived from both its public keys).
    pub workload: String,
    pub workload_sign_key: String,
    pub workload_enc_key: String,
    /// The owner issuer's device id.
    pub issuer: String,
    pub issued_at: u64,
    pub expires_at: u64,
    /// How long the broker may rely on a cached revocation list when its online source does not answer.
    pub offline_grace_secs: u64,
    pub principals: Vec<PrincipalSpec>,
    /// Server programs. A broker from before this field refuses the whole credential.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<ProgramSpec>,
    pub shares: Vec<ShareSpec>,
}

/// A platform-neutral absolute path check: the desktop that issues a credential and the machine that reads it may not
/// be the same operating system, and `Path::is_absolute` answers for the one it runs on.
fn absolute_path(path: &str) -> bool {
    let drive = matches!(path.as_bytes(), [d, b':', b'\\' | b'/', ..] if d.is_ascii_alphabetic());
    path.len() <= 520
        && !path.chars().any(char::is_control)
        && (path.starts_with('/') || path.starts_with("\\\\") || drive)
}

/// A Unix user name or numeric id, safe to pass to `id` as an argument.
fn system_user(user: &str) -> bool {
    !user.is_empty()
        && user.len() <= 64
        && !user.starts_with('-')
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// A systemd service unit name.
fn unit_name(unit: &str) -> bool {
    unit.len() <= 255
        && unit.strip_suffix(".service").is_some_and(|stem| {
            !stem.is_empty()
                && stem.chars().all(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_' | '.' | '\\' | '@')
                })
        })
}

fn device_id(text: &str) -> bool {
    hex_array::<16>(text).is_some()
}

impl Body {
    /// The structure checks. They hold the credential to the limits the agent module enforces when the broker pairs it, so a
    /// credential that passes here is not refused there for its shape.
    pub fn check(&self) -> Result<(), &'static str> {
        let id_ok = self
            .id
            .strip_prefix("wl_")
            .is_some_and(|rest| hex_array::<16>(rest).is_some());
        if !id_ok {
            return Err("the credential id is not valid");
        }
        if !is_display_name(&self.label, 80) {
            return Err("the machine name is not valid");
        }
        if !device_id(&self.workload) || !device_id(&self.issuer) {
            return Err("a device id is not valid");
        }
        if hex_array::<32>(&self.workload_sign_key).is_none()
            || hex_decode(&self.workload_enc_key)
                .is_none_or(|bytes| KemKey::from_bytes(&bytes).is_err())
        {
            return Err("a workload key is not valid");
        }
        if self.expires_at <= self.issued_at || self.expires_at - self.issued_at > MAX_VALIDITY_SECS
        {
            return Err("the validity period is not allowed");
        }
        if self.offline_grace_secs > MAX_GRACE_SECS {
            return Err("the offline grace is too long");
        }
        if (self.principals.is_empty() && self.programs.is_empty())
            || self.principals.len() > MAX_PRINCIPALS
        {
            return Err("the number of agents is not allowed");
        }
        if self.programs.len() > MAX_PROGRAMS {
            return Err("too many programs");
        }
        if self.shares.len() > MAX_SHARES {
            return Err("too many shared credentials");
        }
        for (index, share) in self.shares.iter().enumerate() {
            let unique = self.shares.iter().skip(index + 1).all(|s| s.id != share.id);
            if !is_ident(&share.id, 64)
                || !unique
                || hex_array::<32>(&share.sealed_sha256).is_none()
            {
                return Err("a shared credential is not valid");
            }
        }
        for (index, principal) in self.principals.iter().enumerate() {
            let unique = self
                .principals
                .iter()
                .skip(index + 1)
                .all(|p| p.name != principal.name);
            if !unique {
                return Err("two agents have one name");
            }
            self.check_principal(principal)?;
        }
        self.check_programs()
    }

    fn check_programs(&self) -> Result<(), &'static str> {
        for (index, program) in self.programs.iter().enumerate() {
            let later = self.programs.iter().skip(index + 1);
            for other in later {
                if other.name == program.name {
                    return Err("two programs have one name");
                }
                if program.unit.is_some() && other.unit == program.unit {
                    return Err("two programs have one unit");
                }
            }
            if !is_ident(&program.name, 64) {
                return Err("a program name is not valid");
            }
            if !system_user(&program.user) {
                return Err("a program user is not valid");
            }
            if program.unit.as_deref().is_some_and(|u| !unit_name(u)) {
                return Err("a program unit is not valid");
            }
            if program.keys.is_empty() || program.keys.len() > MAX_KEYS {
                return Err("the number of keys of a program is not allowed");
            }
            for (at, key) in program.keys.iter().enumerate() {
                let unique = program.keys.iter().skip(at + 1).all(|k| k.name != key.name);
                let known = self.shares.iter().any(|s| s.id == key.share);
                if !is_ident(&key.name, 128) || !unique || !known {
                    return Err("a program key is not valid");
                }
            }
        }
        Ok(())
    }

    fn check_principal(&self, principal: &PrincipalSpec) -> Result<(), &'static str> {
        if !is_display_name(&principal.name, 80) {
            return Err("an agent name is not valid");
        }
        if principal.harness.len() > 64
            || !principal
                .harness
                .chars()
                .all(|c| c.is_ascii_graphic() || c == ' ')
        {
            return Err("an agent harness is not valid");
        }
        if !absolute_path(&principal.executable) {
            return Err("an agent program path is not absolute");
        }
        if let Some(user) = &principal.user {
            let ok = !user.is_empty()
                && user.len() <= 128
                && user.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
            if !ok {
                return Err("an agent user is not valid");
            }
        }
        if principal.aliases.len() > MAX_ALIASES || principal.grants.len() > MAX_GRANTS {
            return Err("an agent has too many services or grants");
        }
        for (index, alias) in principal.aliases.iter().enumerate() {
            let unique = principal
                .aliases
                .iter()
                .skip(index + 1)
                .all(|a| a.alias != alias.alias);
            let known_share = self.shares.iter().any(|s| s.id == alias.share);
            if !is_ident(&alias.alias, 64)
                || !is_ident(&alias.connector, 64)
                || !is_ident(&alias.secret_field, 64)
                || !unique
                || !known_share
            {
                return Err("a service alias is not valid");
            }
        }
        for grant in &principal.grants {
            let known_alias = principal.aliases.iter().any(|a| a.alias == grant.alias);
            if !known_alias
                || !is_ident(&grant.operation, 64)
                || grant.uses == 0
                || grant.uses > MAX_USES
            {
                return Err("a grant is not valid");
            }
        }
        match &principal.oidc {
            Some(spec) => spec.check(),
            None => Ok(()),
        }
    }

    /// Signs this credential with the owner's issuer key.
    pub fn to_signed(&self, issuer: &DeviceKeys) -> Result<Signed, &'static str> {
        self.check()?;
        let body =
            serde_json::to_string(self).map_err(|_| "the credential could not be encoded")?;
        Ok(Signed::sign(CREDENTIAL_FORMAT, body, issuer))
    }

    /// Reads a signed credential: the pinned signer, the signature and the structure are all checked.
    pub fn open(signed: &Signed, pinned: &[u8; 32]) -> Result<Body, &'static str> {
        let text = signed.verify(CREDENTIAL_FORMAT, pinned)?;
        let body: Body =
            serde_json::from_str(text).map_err(|_| "the credential is not readable")?;
        body.check()?;
        Ok(body)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::text::hex_encode;

    pub fn sample(issuer: &DeviceKeys) -> Body {
        let workload = DeviceKeys::generate().unwrap();
        Body {
            id: format!("wl_{}", "ab".repeat(16)),
            label: "Build machine 01".to_string(),
            workload: workload.id().as_str().to_string(),
            workload_sign_key: hex_encode(&workload.sign_public()),
            workload_enc_key: hex_encode(workload.enc_public().as_bytes()),
            issuer: issuer.id().as_str().to_string(),
            issued_at: 1_000,
            expires_at: 1_000 + 86_400,
            offline_grace_secs: 3_600,
            principals: vec![PrincipalSpec {
                name: "Release bot".to_string(),
                harness: "ci".to_string(),
                executable: "/usr/local/bin/rp-mcp".to_string(),
                user: None,
                aliases: vec![AliasSpec {
                    alias: "github.main".to_string(),
                    connector: "github".to_string(),
                    share: "sh_one".to_string(),
                    secret_field: "token".to_string(),
                }],
                grants: vec![GrantSpec {
                    alias: "github.main".to_string(),
                    operation: "pr.list".to_string(),
                    uses: 100,
                }],
                oidc: None,
            }],
            programs: Vec::new(),
            shares: vec![ShareSpec {
                id: "sh_one".to_string(),
                sealed_sha256: "cd".repeat(32),
            }],
        }
    }

    #[test]
    fn a_sample_is_valid_and_round_trips_through_a_signature() {
        let owner = DeviceKeys::generate().unwrap();
        let body = sample(&owner);
        let signed = body.to_signed(&owner).unwrap();
        assert_eq!(Body::open(&signed, &owner.sign_public()).unwrap(), body);
        let other = DeviceKeys::generate().unwrap();
        assert!(Body::open(&signed, &other.sign_public()).is_err());
    }

    #[test]
    fn the_limits_are_enforced() {
        let owner = DeviceKeys::generate().unwrap();
        let mut long = sample(&owner);
        long.expires_at = long.issued_at + MAX_VALIDITY_SECS + 1;
        assert!(long.check().is_err());
        let mut backwards = sample(&owner);
        backwards.expires_at = backwards.issued_at;
        assert!(backwards.check().is_err());
        let mut grace = sample(&owner);
        grace.offline_grace_secs = MAX_GRACE_SECS + 1;
        assert!(grace.check().is_err());
        let mut relative = sample(&owner);
        relative.principals[0].executable = "bin/rp-mcp".to_string();
        assert!(relative.check().is_err());
        let mut windows = sample(&owner);
        windows.principals[0].executable = "C:\\Tools\\rp-mcp.exe".to_string();
        assert!(windows.check().is_ok());
    }

    #[test]
    fn a_program_credential_needs_no_agent_and_is_held_to_its_shape() {
        let owner = DeviceKeys::generate().unwrap();
        let mut body = sample(&owner);
        body.principals.clear();
        assert!(body.check().is_err(), "neither an agent nor a program");
        let program = ProgramSpec {
            name: "shop".to_string(),
            user: "shop".to_string(),
            unit: Some("shop.service".to_string()),
            keys: vec![KeySpec {
                name: "stripe_key".to_string(),
                share: "sh_one".to_string(),
            }],
        };
        body.programs = vec![program.clone()];
        assert_eq!(body.check(), Ok(()));
        for spoil in [
            (|p: &mut ProgramSpec| p.user = "-u".to_string()) as fn(&mut ProgramSpec),
            |p| p.unit = Some("shop.socket".to_string()),
            |p| p.unit = Some("a/b.service".to_string()),
            |p| p.keys[0].share = "sh_missing".to_string(),
            |p| p.keys[0].name = "a b".to_string(),
            |p| p.keys.clear(),
        ] {
            let mut bad = body.clone();
            spoil(&mut bad.programs[0]);
            assert!(bad.check().is_err(), "{:?}", bad.programs[0]);
        }
        body.programs.push(program);
        assert!(body.check().is_err(), "one name twice");
    }

    #[test]
    fn a_grant_or_alias_must_point_at_something_that_exists() {
        let owner = DeviceKeys::generate().unwrap();
        let mut grant = sample(&owner);
        grant.principals[0].grants[0].alias = "nothing".to_string();
        assert!(grant.check().is_err());
        let mut share = sample(&owner);
        share.principals[0].aliases[0].share = "sh_missing".to_string();
        assert!(share.check().is_err());
        let mut budget = sample(&owner);
        budget.principals[0].grants[0].uses = MAX_USES + 1;
        assert!(budget.check().is_err());
    }
}
