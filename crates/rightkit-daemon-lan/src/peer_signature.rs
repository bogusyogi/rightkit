//! Server-side peer code-signature check for hosts that accept only signed peers
//! (rightkit#1319, and the peer-identity half of rightkit#1501).
//!
//! `Listener::accept` proves the peer runs as the current user, and
//! nothing more. [`verify_peer`] takes the [`PeerIdentity`] of an accepted connection and a
//! [`PeerPolicy`] and answers whether the process behind it is code-signed by one of the
//! identities the policy names, so a raw-`Listener` host (the shared speech service) and a
//! `Handler` host (an owner-only route such as the licence-snapshot delivery) use the same RightKit
//! code instead of carrying Security.framework or `WinVerifyTrust` FFI of their own.
//!
//! * **macOS** - `SecCodeCopyGuestWithAttributes` with `kSecGuestAttributeAudit` from the peer's
//!   audit token (the kernel's record of the connecting process instance, never a bare pid that
//!   could be reused), then `SecCodeCheckValidity` against
//!   `anchor apple generic and certificate leaf[subject.OU] = "<team id>"`. This is dynamic
//!   validation of the running code: unsigned, ad-hoc and other-team code cannot satisfy it.
//! * **Windows** - `WinVerifyTrust` (no UI, cached URL retrieval only) on the peer's image path
//!   as the kernel reports it for the process handle that is open during the check, then the
//!   leaf signer's common name against the policy. The check covers the image file on disk at
//!   verification time; Windows offers no handle-bound proof that the running pages equal that
//!   file.
//! * **Elsewhere** - no signing identity exists, so every peer is refused
//!   ([`HostIdentityReason::Unverified`]).
//!
//! Fail closed: a policy that names no identity for this platform, a peer with no audit token or
//! a pid that is not the process that connected, a process that exited, an unreadable image, an
//! unsigned or untrusted binary and a signer that is not named are all `Err`. A pid is pinned by
//! its start time recorded at accept (the same pin as
//! [`CallContext::verify_peer_executable`](crate::CallContext::verify_peer_executable)).

use crate::host_identity::{verify_peer_process, HostExpectation, HostIdentityError, HostProcess};
use crate::peer::PeerIdentity;
use std::path::{Path, PathBuf};

/// A code-signing identity a peer may carry.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SigningIdentity {
    /// macOS: the Apple Developer team identifier (`kSecCodeInfoTeamIdentifier`, the leaf
    /// certificate's `subject.OU`), exactly ten upper-case letters or digits. Anything else
    /// never matches (the value is spliced into a requirement string, so it is refused rather
    /// than escaped).
    MacTeamId(String),
    /// macOS: a Developer ID Application signature with this exact team and code-signing
    /// identifier. Use this identity alone when a same-team executable must not be admitted.
    MacDeveloperId {
        /// Apple Developer team identifier.
        team_id: String,
        /// The signed executable's code-signing identifier.
        identifier: String,
    },
    /// Windows: the common name of the Authenticode leaf signer certificate, compared exactly
    /// and case-sensitively. An empty name never matches.
    WindowsCommonName(String),
}

/// Which signed peers a host accepts. Build it with [`PeerPolicy::signed_by`] and
/// [`or_signed_by`](Self::or_signed_by); only the identities that belong to the running
/// platform are consulted, and a policy with none for it refuses every peer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PeerPolicy {
    signers: Vec<SigningIdentity>,
    executables: Vec<PathBuf>,
}

impl PeerPolicy {
    /// Accept a peer signed by `identity`.
    pub fn signed_by(identity: SigningIdentity) -> Self {
        Self {
            signers: vec![identity],
            executables: Vec::new(),
        }
    }

    /// Also accept a peer signed by `identity` (the macOS and the Windows identity of one
    /// product, say).
    #[must_use]
    pub fn or_signed_by(mut self, identity: SigningIdentity) -> Self {
        self.signers.push(identity);
        self
    }

    /// Additionally require the peer's executable to be one of these paths (compared as
    /// [`HostExpectation`] compares). Without any, the signature alone decides.
    #[must_use]
    pub fn only_executable(mut self, path: impl Into<PathBuf>) -> Self {
        self.executables.push(path.into());
        self
    }

    /// The identities this policy names.
    pub fn signers(&self) -> &[SigningIdentity] {
        &self.signers
    }

    /// This policy as a [`HostExpectation`] (the optional executable pins plus the signature
    /// verifier), for an API that takes an expectation, such as
    /// `LicenseGate::deliver_from_owner(cx, &policy.host_expectation(), frame)` in
    /// `rightkit-agent-server` (rightkit#1501). Used with `CallContext::verify_peer_executable`
    /// it gives the same answer as `CallContext::verify_peer_signed`.
    pub fn host_expectation(&self) -> HostExpectation {
        expectation(self)
    }
}

/// The private-IPC method that carries the owner's licence snapshot (rightkit#1501). The host
/// registers it on its private service and allows only the owner app; its handler authenticates
/// the peer with [`CallContext::verify_peer_signed`](crate::CallContext::verify_peer_signed) or a
/// [`PeerPolicy::host_expectation`] before reading the frame, so the loopback HTTP route
/// `/internal/license-snapshot` (bearer token only) can be retired.
pub const LICENSE_SNAPSHOT_METHOD: &str = "license.snapshot";

/// Why a signature check did not admit a binary.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SignatureError {
    /// The check ran and the binary does not satisfy it: unsigned, ad-hoc, untrusted chain or a
    /// signer that is not the one named. Carries the OS reason.
    NotSigned(String),
    /// The check could not run to an answer (no audit token, process gone, unreadable file).
    Unverifiable(String),
    /// This platform has no signing identity to check.
    Unsupported(&'static str),
}

impl std::fmt::Display for SignatureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SignatureError::NotSigned(why) => {
                write!(f, "the code signature is not acceptable ({why})")
            }
            SignatureError::Unverifiable(why) => {
                write!(f, "the code signature could not be checked ({why})")
            }
            SignatureError::Unsupported(why) => {
                write!(f, "code signatures are not checked here ({why})")
            }
        }
    }
}

impl std::error::Error for SignatureError {}

/// Is the process behind `peer` (the identity recorded when the connection was accepted) one the
/// `policy` admits? Returns the identified process, the same [`HostProcess`] the executable check
/// returns, so the caller can log its pid and path.
///
/// Call it per connection, before reading a request, and do not cache the answer past the
/// connection. See the module docs for what each platform verifies and for the fail-closed rules.
pub fn verify_peer(
    peer: &PeerIdentity,
    policy: &PeerPolicy,
) -> Result<HostProcess, HostIdentityError> {
    verify_peer_process(Some(peer), &expectation(policy))
}

/// Is the process that launched this one (our parent process) code-signed by one of the
/// identities `policy` names?
///
/// * **macOS** - `SecCodeCopyGuestWithAttributes` with `kSecGuestAttributePid` on `getppid()`,
///   checked against the policy's requirements, then `getppid()` confirmed unchanged so the pid
///   was not reused meanwhile.
/// * **Windows** - walks the process snapshot for our parent pid, verifies `parent.created <= own.created`,
///   holds the parent's image open with `FILE_SHARE_READ`, re-checks the path, and verifies its
///   Authenticode leaf signer against `policy`.
/// * **Elsewhere** - returns [`SignatureError::Unsupported`].
pub fn verify_parent_signed(policy: &PeerPolicy) -> Result<(), SignatureError> {
    if policy.signers.is_empty() {
        return Err(SignatureError::NotSigned(
            "the policy names no signing identity".to_string(),
        ));
    }
    platform::check_parent(&policy.signers)
}

/// The [`HostExpectation`] that encodes `policy`: the optional executable pins plus a verifier
/// that runs the platform signature check. Used by [`verify_peer`] and by
/// `CallContext::verify_peer_signed`.
pub(crate) fn expectation(policy: &PeerPolicy) -> HostExpectation {
    let signers = policy.signers.clone();
    let check = move |host: &HostProcess| check_signature(host, &signers);
    let mut expect = HostExpectation::any_executable_verified(check.clone());
    if !policy.executables.is_empty() {
        expect = HostExpectation::any_of(policy.executables.clone()).with_verifier(check);
    }
    expect
}

fn check_signature(host: &HostProcess, signers: &[SigningIdentity]) -> Result<(), String> {
    if signers.is_empty() {
        return Err("the policy names no signing identity".to_string());
    }
    platform::check(host, signers).map_err(|e| e.to_string())
}

/// What `WinVerifyTrust` established about a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticodeSigner {
    /// The common name of the leaf signer certificate.
    pub common_name: String,
}

/// Expected Authenticode publisher whose short-lived leaf certificates rotate.
/// All values must come from trusted caller policy, independently of the candidate file.
#[derive(Debug, Clone, Copy)]
pub struct WindowsPublisherPolicy<'a> {
    /// Exact signer common name.
    pub common_name: &'a str,
    /// Publisher-specific OID in the signed leaf's enhanced key usage extension.
    pub identity_eku: &'a str,
    /// SHA-256 of the DER-encoded CA one level below the root.
    pub parent_ca_sha256: [u8; 32],
    /// SHA-256 of the DER-encoded trust root.
    pub root_ca_sha256: [u8; 32],
}

/// Verify the Authenticode signature of the file at `path` (Windows, `WinVerifyTrust` with no UI
/// and cached URL retrieval only) and return its signer (rightkit#405). With
/// `expected_common_name` the signer's common name must equal it exactly. On other platforms
/// the answer is [`SignatureError::Unsupported`]: nothing is ever reported as verified there.
pub fn verify_authenticode(
    path: &Path,
    expected_common_name: Option<&str>,
) -> Result<AuthenticodeSigner, SignatureError> {
    platform::authenticode(path, expected_common_name)
}

/// Verify Authenticode against an already open executable. Windows derives the provider
/// path from the handle and supplies that same handle to WinVerifyTrust. The caller must
/// keep writes excluded and independently bind product identity and launch to the file.
/// Other platforms return [`SignatureError::Unsupported`].
pub fn verify_held_authenticode(
    file: &std::fs::File,
    expected_common_name: Option<&str>,
) -> Result<AuthenticodeSigner, SignatureError> {
    #[cfg(windows)]
    {
        let path = rightkit_fs::handle::final_path_verbatim(file).map_err(|error| {
            SignatureError::Unverifiable(format!("cannot resolve held executable: {error}"))
        })?;
        platform::authenticode_with_handle(&path, expected_common_name, Some(file), None)
    }
    #[cfg(not(windows))]
    {
        let _ = (file, expected_common_name);
        Err(SignatureError::Unsupported(
            "Authenticode is a Windows signature",
        ))
    }
}

/// Verify a write-excluded, open Windows executable against trusted publisher policy.
/// Require WinVerifyTrust revocation checks and a verified chain matching the explicit pins.
/// The caller must retain the same file for product identity and launch binding.
pub fn verify_held_windows_publisher(
    file: &std::fs::File,
    policy: &WindowsPublisherPolicy<'_>,
) -> Result<AuthenticodeSigner, SignatureError> {
    #[cfg(windows)]
    {
        let path = rightkit_fs::handle::final_path_verbatim(file).map_err(|error| {
            SignatureError::Unverifiable(format!("cannot resolve held executable: {error}"))
        })?;
        platform::authenticode_with_handle(
            &path,
            Some(policy.common_name),
            Some(file),
            Some(policy),
        )
    }
    #[cfg(not(windows))]
    {
        let _ = (file, policy);
        Err(SignatureError::Unsupported(
            "Authenticode is a Windows signature",
        ))
    }
}

/// One attribute of a certificate subject name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WindowsNameAttribute {
    /// Common name (OID 2.5.4.3).
    CommonName,
    /// Organization (OID 2.5.4.10).
    Organization,
    /// Locality (OID 2.5.4.7).
    Locality,
    /// State or province (OID 2.5.4.8).
    StateOrProvince,
    /// Country (OID 2.5.4.6).
    Country,
}

/// A Windows publisher pinned by its whole leaf subject and the chain above it, for publishers
/// whose short-lived leaf certificates rotate (Azure Trusted Signing). All values must come from
/// trusted caller policy, independently of the candidate file. Every field must be non-empty.
#[derive(Debug, Clone, Copy)]
pub struct WindowsPinnedPublisher<'a> {
    /// Leaf subject attributes, each compared exactly and case-sensitively. A missing or empty
    /// attribute on the leaf never matches.
    pub subject: &'a [(WindowsNameAttribute, &'a str)],
    /// Publisher-specific OID that the leaf's enhanced key usage extension must hold, beside the
    /// code-signing usage (1.3.6.1.5.5.7.3.3), which is always required.
    pub identity_eku: &'a str,
    /// The issuing CA's common name must start with this.
    pub issuer_cn_prefix: &'a str,
    /// The issuing CA's organization, compared exactly.
    pub issuer_organization: &'a str,
    /// SHA-1 thumbprint of the CA one level below the root.
    pub parent_ca_sha1: [u8; 20],
    /// SHA-1 thumbprint of the trust root.
    pub root_ca_sha1: [u8; 20],
}

/// Why [`verify_held_windows_pinned_publisher`] refused a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WindowsPublisherRefusal {
    /// Revocation could not be confirmed (no check possible, offline, or the check failed). The
    /// signature is unknown, not known bad.
    RevocationUnconfirmed,
    /// `WinVerifyTrust` did not accept the signature (unsigned, altered, untrusted or revoked),
    /// or the held file's path could not be resolved.
    SignatureInvalid,
    /// The signature is valid but its signer or chain is not the pinned publisher.
    SignerMismatch,
    /// This platform has no Authenticode.
    Unsupported,
}

impl WindowsPublisherRefusal {
    /// The stable reason code a host words for its people.
    pub fn reason_code(self) -> &'static str {
        match self {
            WindowsPublisherRefusal::RevocationUnconfirmed => "trust_unverified",
            WindowsPublisherRefusal::SignerMismatch => "signer_mismatch",
            WindowsPublisherRefusal::SignatureInvalid | WindowsPublisherRefusal::Unsupported => {
                "signature_invalid"
            }
        }
    }
}

impl std::fmt::Display for WindowsPublisherRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            WindowsPublisherRefusal::RevocationUnconfirmed => {
                "revocation of the signature chain could not be confirmed"
            }
            WindowsPublisherRefusal::SignatureInvalid => "the Authenticode signature is not valid",
            WindowsPublisherRefusal::SignerMismatch => "the signer is not the pinned publisher",
            WindowsPublisherRefusal::Unsupported => "Authenticode is a Windows signature",
        })
    }
}

impl std::error::Error for WindowsPublisherRefusal {}

/// Verify a write-excluded, open Windows file against a [`WindowsPinnedPublisher`]:
/// `WinVerifyTrust` (no UI) on that handle with revocation checked over the whole chain except
/// the root, fetched from the network when not cached, then the primary signer's chain must be
/// exactly leaf, issuing CA, parent CA and root, matching every pin. Only a proven valid
/// signature by that publisher is `Ok`; an unconfirmable revocation is
/// [`WindowsPublisherRefusal::RevocationUnconfirmed`], any other `WinVerifyTrust` failure
/// [`WindowsPublisherRefusal::SignatureInvalid`], another signer
/// [`WindowsPublisherRefusal::SignerMismatch`]. The caller must keep writes excluded and
/// independently bind product identity and launch to the same file. Other platforms return
/// [`WindowsPublisherRefusal::Unsupported`].
pub fn verify_held_windows_pinned_publisher(
    file: &std::fs::File,
    publisher: &WindowsPinnedPublisher<'_>,
) -> Result<(), WindowsPublisherRefusal> {
    #[cfg(windows)]
    {
        platform::pinned_publisher(file, publisher)
    }
    #[cfg(not(windows))]
    {
        let _ = (file, publisher);
        Err(WindowsPublisherRefusal::Unsupported)
    }
}

/// The macOS code requirement for `team_id`, or `None` when it is not a ten-character
/// upper-case alphanumeric team identifier.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn mac_requirement(team_id: &str) -> Option<String> {
    let valid = team_id.len() == 10
        && team_id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    valid.then(|| format!("anchor apple generic and certificate leaf[subject.OU] = \"{team_id}\""))
}

#[cfg(any(target_os = "macos", test))]
fn mac_developer_id_requirement(team_id: &str, identifier: &str) -> Option<String> {
    if identifier.is_empty()
        || !identifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return None;
    }
    let team = mac_requirement(team_id)?;
    // Match the Developer ID Application certificate requirements used by RightKitUpdate.
    Some(format!(
        "{team} and identifier \"{identifier}\" \
         and certificate 1[field.1.2.840.113635.100.6.2.6] \
         and certificate leaf[field.1.2.840.113635.100.6.1.13]"
    ))
}

/// Exact, case-sensitive signer common-name match. An empty name never matches.
#[cfg(windows)]
pub(crate) fn signer_matches(found: &str, expected: &str) -> bool {
    !found.is_empty() && found == expected
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{
        mac_developer_id_requirement, mac_requirement, AuthenticodeSigner, SignatureError,
        SigningIdentity,
    };
    use crate::host_identity::HostProcess;
    use core_foundation::base::TCFType;
    use core_foundation::data::CFData;
    use security_framework::os::macos::code_signing::{
        Flags, GuestAttributes, SecCode, SecRequirement,
    };
    use std::path::Path;

    pub(super) fn authenticode(
        _path: &Path,
        _expected: Option<&str>,
    ) -> Result<AuthenticodeSigner, SignatureError> {
        Err(SignatureError::Unsupported(
            "Authenticode is a Windows signature",
        ))
    }

    pub(super) fn check(
        host: &HostProcess,
        signers: &[SigningIdentity],
    ) -> Result<(), SignatureError> {
        // The audit token names one process instance; a bare pid can be reused between accept
        // and check, so a peer without a token is not verified.
        let Some(token) = host.audit_token else {
            return Err(SignatureError::Unverifiable(
                "the kernel gave no audit token for the peer".into(),
            ));
        };
        let mut requirements = signers.iter().filter_map(|s| match s {
            SigningIdentity::MacTeamId(team) => Some(mac_requirement(team)),
            SigningIdentity::MacDeveloperId {
                team_id,
                identifier,
            } => Some(mac_developer_id_requirement(team_id, identifier)),
            _ => None,
        });
        let Some(first) = requirements.next() else {
            return Err(SignatureError::Unsupported(
                "the policy names no macOS team identifier",
            ));
        };
        let mut last = verify_audit_token(&token, first.as_deref());
        for requirement in requirements {
            if last.is_ok() {
                break;
            }
            last = verify_audit_token(&token, requirement.as_deref());
        }
        last
    }

    pub(super) fn check_parent(signers: &[SigningIdentity]) -> Result<(), SignatureError> {
        use std::os::unix::process::parent_id;

        let parent = parent_id();
        let pid = i32::try_from(parent)
            .ok()
            .filter(|pid| *pid > 1)
            .ok_or_else(|| {
                SignatureError::Unverifiable("the parent process is gone".to_string())
            })?;
        let mut requirements = signers.iter().filter_map(|s| match s {
            SigningIdentity::MacTeamId(team) => Some(mac_requirement(team)),
            SigningIdentity::MacDeveloperId {
                team_id,
                identifier,
            } => Some(mac_developer_id_requirement(team_id, identifier)),
            _ => None,
        });
        let Some(first) = requirements.next() else {
            return Err(SignatureError::Unsupported(
                "the policy names no macOS team identifier",
            ));
        };
        let mut attributes = GuestAttributes::new();
        attributes.set_pid(pid);
        let guest = SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE).map_err(
            |error| {
                SignatureError::Unverifiable(format!(
                    "parent code object not found (OSStatus {}): {error}",
                    error.code()
                ))
            },
        )?;
        let verify_req = |req: Option<&str>| -> Result<(), SignatureError> {
            let Some(text) = req else {
                return Err(SignatureError::Unverifiable(
                    "the configured macOS signing identity is malformed".into(),
                ));
            };
            let requirement: SecRequirement = text.parse().map_err(|error| {
                SignatureError::Unverifiable(format!("requirement did not compile: {error}"))
            })?;
            guest
                .check_validity(Flags::NONE, &requirement)
                .map_err(|error| {
                    SignatureError::NotSigned(format!(
                        "code requirement not satisfied (OSStatus {}): {error}",
                        error.code()
                    ))
                })
        };
        let mut last = verify_req(first.as_deref());
        for requirement in requirements {
            if last.is_ok() {
                break;
            }
            last = verify_req(requirement.as_deref());
        }
        last?;
        if parent_id() != parent {
            return Err(SignatureError::Unverifiable(
                "the parent process exited while it was being checked".to_string(),
            ));
        }
        Ok(())
    }

    /// `SecCodeCopyGuestWithAttributes(kSecGuestAttributeAudit)` then `SecCodeCheckValidity`
    /// against the configured requirement.
    fn verify_audit_token(
        token: &[u32; 8],
        requirement: Option<&str>,
    ) -> Result<(), SignatureError> {
        let Some(text) = requirement else {
            return Err(SignatureError::Unverifiable(
                "the configured macOS signing identity is malformed".into(),
            ));
        };
        let requirement: SecRequirement = text.parse().map_err(|error| {
            SignatureError::Unverifiable(format!("requirement did not compile: {error}"))
        })?;
        let mut bytes = [0u8; 32];
        for (i, word) in token.iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&word.to_ne_bytes());
        }
        let data = CFData::from_buffer(&bytes);
        let mut attributes = GuestAttributes::new();
        attributes.set_audit_token(data.as_concrete_TypeRef());
        let guest = SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE).map_err(
            |error| {
                SignatureError::Unverifiable(format!(
                    "peer code object not found (OSStatus {}): {error}",
                    error.code()
                ))
            },
        )?;
        guest
            .check_validity(Flags::NONE, &requirement)
            .map_err(|error| {
                SignatureError::NotSigned(format!(
                    "code requirement not satisfied (OSStatus {}): {error}",
                    error.code()
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::mac_developer_id_requirement;

    #[test]
    fn developer_id_requirement_binds_team_identifier_and_certificate() {
        let requirement = mac_developer_id_requirement("ABC1234567", "com.example.app.cli");
        assert_eq!(
            requirement.as_deref(),
            Some(
                "anchor apple generic and certificate leaf[subject.OU] = \"ABC1234567\" \
                 and identifier \"com.example.app.cli\" \
                 and certificate 1[field.1.2.840.113635.100.6.2.6] \
                 and certificate leaf[field.1.2.840.113635.100.6.1.13]"
            )
        );
        assert!(mac_developer_id_requirement("bad", "com.example.app.cli").is_none());
        assert!(mac_developer_id_requirement("ABC1234567", "").is_none());
        assert!(mac_developer_id_requirement("ABC1234567", "x\" or true").is_none());
    }

    /// Gate, which starts these tests, is signed itself: the signers here are ones nothing is signed by.
    #[test]
    fn parent_signature_check_refuses_a_parent_of_another_signer() {
        let policy = super::PeerPolicy::signed_by(super::SigningIdentity::MacTeamId(
            "ABC1234567".to_string(),
        ))
        .or_signed_by(super::SigningIdentity::WindowsCommonName(
            "Example Signer LLC".to_string(),
        ));
        assert!(super::verify_parent_signed(&policy).is_err());
        assert!(super::verify_parent_signed(&super::PeerPolicy::default()).is_err());
    }
}

#[cfg(windows)]
mod platform {
    use super::{
        signer_matches, AuthenticodeSigner, SignatureError, SigningIdentity, WindowsNameAttribute,
        WindowsPinnedPublisher, WindowsPublisherPolicy, WindowsPublisherRefusal,
    };
    use crate::host_identity::HostProcess;
    use std::ffi::{c_void, CStr, OsString};
    use std::fs::File;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{
        CERT_E_REVOCATION_FAILURE, CRYPT_E_NO_REVOCATION_CHECK, CRYPT_E_REVOCATION_OFFLINE, HANDLE,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Security::Cryptography::{
        szOID_COMMON_NAME, szOID_COUNTRY_NAME, szOID_LOCALITY_NAME, szOID_ORGANIZATION_NAME,
        szOID_STATE_OR_PROVINCE_NAME, CertGetCertificateContextProperty, CertGetEnhancedKeyUsage,
        CertGetNameStringW, CryptHashCertificate2, CERT_CONTEXT,
        CERT_FIND_EXT_ONLY_ENHKEY_USAGE_FLAG, CERT_NAME_ATTR_TYPE, CERT_SHA1_HASH_PROP_ID,
        CERT_TRUST_IS_OFFLINE_REVOCATION, CERT_TRUST_IS_REVOKED,
        CERT_TRUST_REVOCATION_STATUS_UNKNOWN, CTL_USAGE,
    };
    use windows_sys::Win32::Security::WinTrust::{
        WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain,
        WTHelperProvDataFromStateData, WinVerifyTrust, CRYPT_PROVIDER_SGNR,
        WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
        WINTRUST_SIGNATURE_SETTINGS, WSS_VERIFY_SPECIFIC, WTD_CACHE_ONLY_URL_RETRIEVAL,
        WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT, WTD_REVOKE_NONE,
        WTD_REVOKE_WHOLECHAIN, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };

    pub(super) fn check(
        host: &HostProcess,
        signers: &[SigningIdentity],
    ) -> Result<(), SignatureError> {
        let names: Vec<&str> = signers
            .iter()
            .filter_map(|s| match s {
                SigningIdentity::WindowsCommonName(cn) => Some(cn.as_str()),
                _ => None,
            })
            .collect();
        if names.is_empty() {
            return Err(SignatureError::Unsupported(
                "the policy names no Windows signer",
            ));
        }
        let signer = authenticode(&host.executable, None)?;
        if names.iter().any(|n| signer_matches(&signer.common_name, n)) {
            Ok(())
        } else {
            Err(SignatureError::NotSigned(format!(
                "signed by another publisher ({})",
                signer.common_name
            )))
        }
    }

    pub(super) fn check_parent(signers: &[SigningIdentity]) -> Result<(), SignatureError> {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use std::path::PathBuf;
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        };
        use windows_sys::Win32::System::Threading::{
            GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
            PROCESS_QUERY_LIMITED_INFORMATION,
        };

        let names: Vec<&str> = signers
            .iter()
            .filter_map(|s| match s {
                SigningIdentity::WindowsCommonName(cn) => Some(cn.as_str()),
                _ => None,
            })
            .collect();
        if names.is_empty() {
            return Err(SignatureError::Unsupported(
                "the policy names no Windows signer",
            ));
        }
        let open_proc = |pid: u32| -> Result<(u64, PathBuf, OwnedHandle), SignatureError> {
            let gone = || SignatureError::Unverifiable("the parent process is gone".to_string());
            unsafe {
                let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if raw.is_null() {
                    return Err(gone());
                }
                let held = OwnedHandle::from_raw_handle(raw);
                let zero = FILETIME {
                    dwLowDateTime: 0,
                    dwHighDateTime: 0,
                };
                let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
                if GetProcessTimes(raw, &mut created, &mut exited, &mut kernel, &mut user) == 0 {
                    return Err(gone());
                }
                let mut buffer = vec![0u16; 32_768];
                let mut length = buffer.len() as u32;
                if QueryFullProcessImageNameW(raw, 0, buffer.as_mut_ptr(), &mut length) == 0 {
                    return Err(gone());
                }
                Ok((
                    (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
                    PathBuf::from(OsString::from_wide(
                        buffer.get(..length as usize).unwrap_or(&[]),
                    )),
                    held,
                ))
            }
        };
        let own = std::process::id();
        let (own_created, _, _own_handle) = open_proc(own)?;
        let parent_pid = unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return Err(SignatureError::Unverifiable(
                    "could not list processes".to_string(),
                ));
            }
            let snapshot = OwnedHandle::from_raw_handle(snapshot);
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snapshot.as_raw_handle(), &mut entry);
            let mut found = None;
            while more != 0 {
                if entry.th32ProcessID == own {
                    found = Some(entry.th32ParentProcessID);
                    break;
                }
                more = Process32NextW(snapshot.as_raw_handle(), &mut entry);
            }
            found.ok_or_else(|| {
                SignatureError::Unverifiable("the parent process is gone".to_string())
            })?
        };
        let (parent_created, parent_image, _parent_handle) = open_proc(parent_pid)?;
        if parent_created > own_created {
            return Err(SignatureError::Unverifiable(
                "the parent process was replaced".to_string(),
            ));
        }
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&parent_image)
            .map_err(|e| {
                SignatureError::Unverifiable(format!("parent image could not be opened: {e}"))
            })?;
        if open_proc(parent_pid)?.1 != parent_image {
            return Err(SignatureError::Unverifiable(
                "the parent image changed while being checked".to_string(),
            ));
        }
        let signer = authenticode_with_handle(&parent_image, None, Some(&held), None)?;
        if names.iter().any(|n| signer_matches(&signer.common_name, n)) {
            Ok(())
        } else {
            Err(SignatureError::NotSigned(format!(
                "signed by another publisher ({})",
                signer.common_name
            )))
        }
    }

    pub(super) fn authenticode(
        path: &Path,
        expected: Option<&str>,
    ) -> Result<AuthenticodeSigner, SignatureError> {
        authenticode_with_handle(path, expected, None, None)
    }

    pub(super) fn authenticode_with_handle(
        path: &Path,
        expected: Option<&str>,
        held: Option<&File>,
        publisher: Option<&WindowsPublisherPolicy<'_>>,
    ) -> Result<AuthenticodeSigner, SignatureError> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: structures are zero-initialised then filled; every pointer outlives the
        // WinVerifyTrust calls; the state opened by VERIFY is released by the CLOSE call below
        // on every path.
        unsafe {
            let mut file = WINTRUST_FILE_INFO {
                cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
                pcwszFilePath: wide.as_ptr(),
                hFile: held.map_or(null_mut(), File::as_raw_handle),
                ..Default::default()
            };
            let mut signature = WINTRUST_SIGNATURE_SETTINGS {
                cbStruct: std::mem::size_of::<WINTRUST_SIGNATURE_SETTINGS>() as u32,
                dwIndex: 0,
                dwFlags: WSS_VERIFY_SPECIFIC,
                dwVerifiedSigIndex: u32::MAX,
                ..Default::default()
            };
            let mut data = WINTRUST_DATA {
                cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
                dwUIChoice: WTD_UI_NONE,
                fdwRevocationChecks: if publisher.is_some() {
                    WTD_REVOKE_WHOLECHAIN
                } else {
                    WTD_REVOKE_NONE
                },
                dwUnionChoice: WTD_CHOICE_FILE,
                Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
                dwStateAction: WTD_STATEACTION_VERIFY,
                dwProvFlags: if publisher.is_some() {
                    WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT
                } else {
                    WTD_CACHE_ONLY_URL_RETRIEVAL
                },
                pSignatureSettings: if publisher.is_some() {
                    &mut signature
                } else {
                    null_mut()
                },
                ..Default::default()
            };
            let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
            let status = WinVerifyTrust(
                INVALID_HANDLE_VALUE,
                &mut action,
                (&mut data as *mut WINTRUST_DATA).cast::<c_void>(),
            );
            let outcome = if publisher.is_some()
                && matches!(
                    status,
                    CERT_E_REVOCATION_FAILURE
                        | CRYPT_E_NO_REVOCATION_CHECK
                        | CRYPT_E_REVOCATION_OFFLINE
                ) {
                Err(SignatureError::Unverifiable(format!(
                    "WinVerifyTrust revocation status 0x{:08X}",
                    status as u32
                )))
            } else if status != 0 {
                Err(SignatureError::NotSigned(format!(
                    "WinVerifyTrust 0x{:08X}",
                    status as u32
                )))
            } else if publisher.is_some() && signature.dwVerifiedSigIndex != 0 {
                Err(SignatureError::Unverifiable(
                    "WinVerifyTrust did not verify the primary signature".into(),
                ))
            } else if let Some(signer) = verified_signer(data.hWVTStateData) {
                match signer_common_name(signer) {
                    Some(name) => match expected {
                        Some(expected) if !signer_matches(&name, expected) => {
                            Err(SignatureError::NotSigned(format!(
                                "signed by another publisher ({name})"
                            )))
                        }
                        _ if publisher.is_some_and(|policy| !matches_publisher(signer, policy)) => {
                            Err(SignatureError::NotSigned(
                                "signer's verified certificate chain or identity EKU differs from policy".into(),
                            ))
                        }
                        _ => Ok(AuthenticodeSigner { common_name: name }),
                    },
                    None => Err(SignatureError::Unverifiable(
                        "signer certificate unreadable".into(),
                    )),
                }
            } else {
                Err(SignatureError::Unverifiable(
                    "signer certificate unreadable".into(),
                ))
            };
            data.dwStateAction = WTD_STATEACTION_CLOSE;
            WinVerifyTrust(
                INVALID_HANDLE_VALUE,
                &mut action,
                (&mut data as *mut WINTRUST_DATA).cast::<c_void>(),
            );
            outcome
        }
    }

    // The caller keeps this successful WinVerifyTrust state open for all signer reads.
    unsafe fn verified_signer(state: HANDLE) -> Option<*mut CRYPT_PROVIDER_SGNR> {
        let provider = WTHelperProvDataFromStateData(state);
        if provider.is_null() {
            return None;
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
        (!signer.is_null()).then_some(signer)
    }

    unsafe fn signer_common_name(signer: *mut CRYPT_PROVIDER_SGNR) -> Option<String> {
        let cert = WTHelperGetProvCertFromChain(signer, 0);
        if cert.is_null() || (*cert).pCert.is_null() {
            return None;
        }
        let context = (*cert).pCert;
        let oid = szOID_COMMON_NAME as *const c_void;
        let needed = CertGetNameStringW(context, CERT_NAME_ATTR_TYPE, 0, oid, null_mut(), 0);
        if needed <= 1 {
            return None;
        }
        let mut buf = vec![0u16; needed as usize];
        let written = CertGetNameStringW(
            context,
            CERT_NAME_ATTR_TYPE,
            0,
            oid,
            buf.as_mut_ptr(),
            needed,
        );
        if written <= 1 {
            return None;
        }
        Some(
            OsString::from_wide(&buf[..written as usize - 1])
                .to_string_lossy()
                .into_owned(),
        )
    }

    /// The signer points into the currently open, successful WinVerifyTrust state.
    unsafe fn matches_publisher(
        signer: *mut CRYPT_PROVIDER_SGNR,
        policy: &WindowsPublisherPolicy<'_>,
    ) -> bool {
        const REVOCATION_ERROR: u32 = CERT_TRUST_IS_REVOKED
            | CERT_TRUST_REVOCATION_STATUS_UNKNOWN
            | CERT_TRUST_IS_OFFLINE_REVOCATION;
        let Some(chain) = (*signer).pChainContext.as_ref() else {
            return false;
        };
        if (*signer).dwError != 0
            || chain.cChain != 1
            || chain.rgpChain.is_null()
            || chain.TrustStatus.dwErrorStatus & REVOCATION_ERROR != 0
        {
            return false;
        }
        let Some(chain) = (*chain.rgpChain).as_ref() else {
            return false;
        };
        // Leaf, issuing CA, pinned parent CA, pinned root. Issuing certificates may rotate.
        if chain.cElement != 4
            || chain.rgpElement.is_null()
            || chain.TrustStatus.dwErrorStatus & REVOCATION_ERROR != 0
        {
            return false;
        }
        let revocation_failed = (0..3).any(|index| {
            (*chain.rgpElement.add(index))
                .as_ref()
                .is_none_or(|element| {
                    element.TrustStatus.dwErrorStatus & REVOCATION_ERROR != 0
                        || element
                            .pRevocationInfo
                            .as_ref()
                            .is_none_or(|info| info.dwRevocationResult != 0)
                })
        });
        if revocation_failed {
            return false;
        }
        let cert_at = |index| {
            (*chain.rgpElement.add(index))
                .as_ref()
                .map(|element| element.pCertContext)
                .filter(|context| !context.is_null())
        };
        let (Some(leaf), Some(parent), Some(root)) = (cert_at(0), cert_at(2), cert_at(3)) else {
            return false;
        };
        let verified_leaf = WTHelperGetProvCertFromChain(signer, 0);
        if verified_leaf.is_null() || (*verified_leaf).pCert.is_null() {
            return false;
        }
        certificate_sha256(leaf)
            .is_some_and(|digest| certificate_sha256((*verified_leaf).pCert) == Some(digest))
            && certificate_sha256(parent) == Some(policy.parent_ca_sha256)
            && certificate_sha256(root) == Some(policy.root_ca_sha256)
            && publisher_ekus_match(leaf, policy.identity_eku)
    }

    unsafe fn certificate_sha256(cert: *const CERT_CONTEXT) -> Option<[u8; 32]> {
        let mut digest = [0u8; 32];
        let mut size = digest.len() as u32;
        let ok = CryptHashCertificate2(
            windows_sys::core::w!("SHA256"),
            0,
            null(),
            (*cert).pbCertEncoded,
            (*cert).cbCertEncoded,
            digest.as_mut_ptr(),
            &mut size,
        );
        (ok != 0 && size as usize == digest.len()).then_some(digest)
    }

    unsafe fn publisher_ekus_match(cert: *const CERT_CONTEXT, identity: &str) -> bool {
        const CODE_SIGNING: &[u8] = b"1.3.6.1.5.5.7.3.3";
        if identity.is_empty() || identity.as_bytes() == CODE_SIGNING || identity == "2.5.29.37.0" {
            return false;
        }
        let flags = CERT_FIND_EXT_ONLY_ENHKEY_USAGE_FLAG;
        let mut size = 0;
        if CertGetEnhancedKeyUsage(cert, flags, null_mut(), &mut size) == 0
            || !(std::mem::size_of::<CTL_USAGE>() as u32..=65_536).contains(&size)
        {
            return false;
        }
        let mut buffer = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
        let usage = buffer.as_mut_ptr().cast::<CTL_USAGE>();
        if CertGetEnhancedKeyUsage(cert, flags, usage, &mut size) == 0
            || (*usage).cUsageIdentifier == 0
            || (*usage).rgpszUsageIdentifier.is_null()
        {
            return false;
        }
        let ids = std::slice::from_raw_parts(
            (*usage).rgpszUsageIdentifier,
            (*usage).cUsageIdentifier as usize,
        );
        let mut code_signing = false;
        let mut publisher = false;
        for &id in ids {
            if id.is_null() {
                return false;
            }
            let oid = CStr::from_ptr(id.cast()).to_bytes();
            code_signing |= oid == CODE_SIGNING;
            publisher |= oid == identity.as_bytes();
        }
        code_signing && publisher
    }

    /// The code-signing enhanced key usage every pinned publisher's leaf must hold.
    const CODE_SIGNING_EKU: &str = "1.3.6.1.5.5.7.3.3";

    pub(super) fn pinned_publisher(
        file: &File,
        publisher: &WindowsPinnedPublisher<'_>,
    ) -> Result<(), WindowsPublisherRefusal> {
        // An empty pin would match vacuously (`all` of nothing, `starts_with("")`), so a policy
        // with one is refused rather than trusted.
        if publisher.subject.is_empty()
            || publisher.subject.iter().any(|(_, want)| want.is_empty())
            || publisher.identity_eku.is_empty()
            || publisher.issuer_cn_prefix.is_empty()
            || publisher.issuer_organization.is_empty()
        {
            return Err(WindowsPublisherRefusal::SignerMismatch);
        }
        let path = rightkit_fs::handle::final_path_verbatim(file)
            .map_err(|_| WindowsPublisherRefusal::SignatureInvalid)?;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: structures are zero-initialised then filled; `file`, `wide` and the structures
        // outlive both WinVerifyTrust calls; the state opened by VERIFY is read only by
        // `pinned_signer` while it is open, and is released by the CLOSE call below on every path.
        unsafe {
            let mut info = WINTRUST_FILE_INFO {
                cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
                pcwszFilePath: wide.as_ptr(),
                hFile: file.as_raw_handle(),
                ..Default::default()
            };
            let mut data = WINTRUST_DATA {
                cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
                dwUIChoice: WTD_UI_NONE,
                fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
                dwUnionChoice: WTD_CHOICE_FILE,
                Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
                dwStateAction: WTD_STATEACTION_VERIFY,
                dwProvFlags: WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
                ..Default::default()
            };
            let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
            let status = WinVerifyTrust(
                INVALID_HANDLE_VALUE,
                &mut action,
                (&mut data as *mut WINTRUST_DATA).cast::<c_void>(),
            );
            let outcome = match status {
                0 => pinned_signer(data.hWVTStateData, publisher),
                CERT_E_REVOCATION_FAILURE
                | CRYPT_E_NO_REVOCATION_CHECK
                | CRYPT_E_REVOCATION_OFFLINE => Err(WindowsPublisherRefusal::RevocationUnconfirmed),
                _ => Err(WindowsPublisherRefusal::SignatureInvalid),
            };
            data.dwStateAction = WTD_STATEACTION_CLOSE;
            WinVerifyTrust(
                INVALID_HANDLE_VALUE,
                &mut action,
                (&mut data as *mut WINTRUST_DATA).cast::<c_void>(),
            );
            outcome
        }
    }

    /// Whether the primary signer of a verified file is the pinned publisher: exactly leaf,
    /// issuing CA, parent CA and root, each as `publisher` says.
    ///
    /// # Safety
    /// `state` is the state data of a successful `WinVerifyTrust` verify that is not closed yet.
    unsafe fn pinned_signer(
        state: HANDLE,
        publisher: &WindowsPinnedPublisher<'_>,
    ) -> Result<(), WindowsPublisherRefusal> {
        const MISMATCH: WindowsPublisherRefusal = WindowsPublisherRefusal::SignerMismatch;
        // SAFETY (whole body): the caller's contract; wintrust returns null for anything it does
        // not hold, every pointer below is checked before it is read, and the chain lives as long
        // as `state`.
        let signer = verified_signer(state).ok_or(MISMATCH)?;
        let context = (*signer).pChainContext.as_ref().ok_or(MISMATCH)?;
        if context.cChain < 1 || context.rgpChain.is_null() {
            return Err(MISMATCH);
        }
        let simple = (*context.rgpChain).as_ref().ok_or(MISMATCH)?;
        if simple.cElement != 4 || simple.rgpElement.is_null() {
            return Err(MISMATCH);
        }
        let mut certs = [null::<CERT_CONTEXT>(); 4];
        for (index, cert) in certs.iter_mut().enumerate() {
            let element = (*simple.rgpElement.add(index)).as_ref().ok_or(MISMATCH)?;
            if element.pCertContext.is_null() {
                return Err(MISMATCH);
            }
            *cert = element.pCertContext;
        }
        let [leaf, issuing, parent, root] = certs;
        let pinned =
            publisher.subject.iter().all(|(attribute, want)| {
                name_attribute(leaf, *attribute).as_deref() == Some(*want)
            }) && {
                let usages = enhanced_key_usages(leaf);
                usages.iter().any(|usage| usage == publisher.identity_eku)
                    && usages.iter().any(|usage| usage == CODE_SIGNING_EKU)
            } && name_by_oid(issuing, szOID_COMMON_NAME)
                .is_some_and(|name| name.starts_with(publisher.issuer_cn_prefix))
                && name_by_oid(issuing, szOID_ORGANIZATION_NAME).as_deref()
                    == Some(publisher.issuer_organization)
                && sha1_thumbprint(parent) == Some(publisher.parent_ca_sha1)
                && sha1_thumbprint(root) == Some(publisher.root_ca_sha1);
        if pinned {
            Ok(())
        } else {
            Err(MISMATCH)
        }
    }

    /// One attribute of a certificate's subject, or `None` when it has none.
    ///
    /// # Safety
    /// `cert` is a live certificate context.
    unsafe fn name_attribute(
        cert: *const CERT_CONTEXT,
        attribute: WindowsNameAttribute,
    ) -> Option<String> {
        let oid = match attribute {
            WindowsNameAttribute::CommonName => szOID_COMMON_NAME,
            WindowsNameAttribute::Organization => szOID_ORGANIZATION_NAME,
            WindowsNameAttribute::Locality => szOID_LOCALITY_NAME,
            WindowsNameAttribute::StateOrProvince => szOID_STATE_OR_PROVINCE_NAME,
            WindowsNameAttribute::Country => szOID_COUNTRY_NAME,
        };
        name_by_oid(cert, oid)
    }

    /// One attribute (`oid`, a NUL-terminated OID string) of a certificate's subject, or `None`
    /// when it has none.
    ///
    /// # Safety
    /// `cert` is a live certificate context.
    unsafe fn name_by_oid(
        cert: *const CERT_CONTEXT,
        oid: windows_sys::core::PCSTR,
    ) -> Option<String> {
        let mut buffer = [0u16; 256];
        // `cert` is live (the caller's contract), `oid` is a NUL-terminated OID string and the
        // buffer's length goes with it.
        let written = CertGetNameStringW(
            cert,
            CERT_NAME_ATTR_TYPE,
            0,
            oid as *const c_void,
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        ) as usize;
        // `written` counts the closing NUL: 1 is an empty string, an absent attribute.
        (written > 1 && written <= buffer.len())
            .then(|| String::from_utf16_lossy(&buffer[..written - 1]))
    }

    /// The certificate's enhanced key usage OIDs, from its extension only (never a property a
    /// local store could have added).
    ///
    /// # Safety
    /// `cert` is a live certificate context.
    unsafe fn enhanced_key_usages(cert: *const CERT_CONTEXT) -> Vec<String> {
        let flags = CERT_FIND_EXT_ONLY_ENHKEY_USAGE_FLAG;
        let mut size = 0u32;
        // SAFETY: `cert` is live; a size query writes only `size`.
        if CertGetEnhancedKeyUsage(cert, flags, null_mut(), &mut size) == 0 || size == 0 {
            return Vec::new();
        }
        // u64 cells keep the CTL_USAGE at the head of the buffer aligned.
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        let usage = buffer.as_mut_ptr().cast::<CTL_USAGE>();
        // SAFETY: the buffer holds at least `size` bytes, aligned for CTL_USAGE.
        if CertGetEnhancedKeyUsage(cert, flags, usage, &mut size) == 0 {
            return Vec::new();
        }
        // SAFETY: on success the buffer holds a CTL_USAGE whose identifiers point into it, each a
        // NUL-terminated string.
        if (*usage).cUsageIdentifier == 0 || (*usage).rgpszUsageIdentifier.is_null() {
            return Vec::new();
        }
        std::slice::from_raw_parts(
            (*usage).rgpszUsageIdentifier,
            (*usage).cUsageIdentifier as usize,
        )
        .iter()
        .filter(|id| !id.is_null())
        .filter_map(|&id| CStr::from_ptr(id.cast()).to_str().ok().map(str::to_owned))
        .collect()
    }

    /// The certificate's SHA-1 thumbprint.
    ///
    /// # Safety
    /// `cert` is a live certificate context.
    unsafe fn sha1_thumbprint(cert: *const CERT_CONTEXT) -> Option<[u8; 20]> {
        let mut hash = [0u8; 20];
        let mut size = hash.len() as u32;
        // SAFETY: `cert` is live; the buffer's size goes with it.
        let ok = CertGetCertificateContextProperty(
            cert,
            CERT_SHA1_HASH_PROP_ID,
            hash.as_mut_ptr().cast::<c_void>(),
            &mut size,
        );
        (ok != 0 && size as usize == hash.len()).then_some(hash)
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    use super::{AuthenticodeSigner, SignatureError, SigningIdentity};
    use crate::host_identity::HostProcess;
    use std::path::Path;

    pub(super) fn authenticode(
        _path: &Path,
        _expected: Option<&str>,
    ) -> Result<AuthenticodeSigner, SignatureError> {
        Err(SignatureError::Unsupported(
            "Authenticode is a Windows signature",
        ))
    }

    /// No signing identity exists on this platform: every peer is unverifiable.
    pub(super) fn check(
        _host: &HostProcess,
        _signers: &[SigningIdentity],
    ) -> Result<(), SignatureError> {
        Err(SignatureError::Unsupported(
            "no peer code-signature verification on this platform",
        ))
    }

    pub(super) fn check_parent(_signers: &[SigningIdentity]) -> Result<(), SignatureError> {
        Err(SignatureError::Unsupported(
            "no parent code-signature verification on this platform",
        ))
    }
}
