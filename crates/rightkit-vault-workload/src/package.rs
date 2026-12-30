//! What the owner carries to the workload machine at the end of an enrollment.
//!
//! ```text
//! Package = { format: "rightpass-workload-package/1",
//!             credential: SignedCredential,
//!             issuer_sign_key, issuer_enc_key   (hex; the machine checks them against the owner's device id the short code authenticated),
//!             shares: [ { id, sealed (hex) } ] }
//! share plaintext = {"field": <secret field name>, "value": <the secret>}
//! ```
//!
//! The package is not secret: the shares are sealed to the workload's key and the credential is signed. It can travel by
//! any channel the owner trusts to deliver it whole; a package that is changed on the way is refused by the signature, the
//! share hashes and the key agreement.
use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::credential::{Body, ShareSpec};
use crate::seal;
use crate::signed::Signed;
use crate::text::{ct_eq, hex_decode, hex_encode, sha256};

/// The `format` of a package.
pub const PACKAGE_FORMAT: &str = "rightpass-workload-package/2";

/// The longest package any side reads.
/// Room for `MAX_SHARES` shares, each with its own hybrid wrap of about 1.1 KiB, in hex.
pub const MAX_PACKAGE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SealedShare {
    pub id: String,
    /// The sealed blob, lower-case hex.
    pub sealed: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub format: String,
    pub credential: Signed,
    pub issuer_sign_key: String,
    pub issuer_enc_key: String,
    pub shares: Vec<SealedShare>,
}

impl Package {
    pub fn to_text(&self) -> Result<String, &'static str> {
        serde_json::to_string(self).map_err(|_| "the package could not be encoded")
    }

    pub fn parse(text: &str) -> Result<Package, &'static str> {
        if text.len() > MAX_PACKAGE_BYTES {
            return Err("the package is too long");
        }
        let package: Package =
            serde_json::from_str(text.trim()).map_err(|_| "the package is not readable")?;
        if package.format != PACKAGE_FORMAT {
            return Err("this is not a workload package");
        }
        Ok(package)
    }

    /// The sealed bytes of share `id`, if the package carries it and it is the blob the credential's signature covers.
    pub fn sealed_share(&self, spec: &ShareSpec) -> Result<Vec<u8>, &'static str> {
        let share = self
            .shares
            .iter()
            .find(|s| s.id == spec.id)
            .ok_or("a shared credential is missing from the package")?;
        let bytes = hex_decode(&share.sealed).ok_or("a shared credential is not readable")?;
        if !ct_eq(
            hex_encode(&sha256(&bytes)).as_bytes(),
            spec.sealed_sha256.as_bytes(),
        ) {
            return Err("a shared credential is not the one the owner signed");
        }
        Ok(bytes)
    }

    /// Opens the share `spec` names with the workload's encryption seed: the field name and the secret.
    pub fn open_share(
        &self,
        body: &Body,
        spec: &ShareSpec,
        enc_seed: &[u8; 32],
    ) -> Result<(String, Zeroizing<String>), &'static str> {
        let sealed = self.sealed_share(spec)?;
        let aad = seal::share_aad(&body.id, &spec.id, &body.workload);
        let plain = seal::open(enc_seed, &aad, &sealed)?;
        parse_share(&plain)
    }
}

#[derive(Serialize)]
struct PlainOut<'a> {
    field: &'a str,
    value: &'a str,
}

#[derive(Deserialize)]
struct PlainIn<'a> {
    #[serde(borrow)]
    field: Cow<'a, str>,
    #[serde(borrow)]
    value: Cow<'a, str>,
}

/// The plaintext of a share. The secret goes straight into a buffer that is zeroed on drop, with no copy in between.
pub fn share_plaintext(field: &str, value: &str) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    serde_json::to_vec(&PlainOut { field, value })
        .map(Zeroizing::new)
        .map_err(|_| "the share could not be encoded")
}

/// Reads a share's plaintext: the field name and the secret. The secret is zeroed on drop. (A secret that holds a character
/// JSON escapes is copied once while it is read; that copy is not zeroed.)
pub fn parse_share(plain: &[u8]) -> Result<(String, Zeroizing<String>), &'static str> {
    const BAD: &str = "a shared credential is not readable";
    let read: PlainIn<'_> = serde_json::from_slice(plain).map_err(|_| BAD)?;
    if read.field.is_empty() || read.value.is_empty() {
        return Err(BAD);
    }
    Ok((
        read.field.to_string(),
        Zeroizing::new(read.value.to_string()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::random_array;
    use rightkit_vault_sync::DeviceKeys;

    #[test]
    fn a_share_is_sealed_hashed_and_opened() {
        let owner = DeviceKeys::generate().unwrap();
        let seed = random_array::<32>().unwrap();
        let public = DeviceKeys::from_seeds(&seed, &seed).unwrap().enc_public();
        let mut body = crate::credential::tests::sample(&owner);
        let aad = seal::share_aad(&body.id, "sh_one", &body.workload);
        let plain = share_plaintext("token", "synthetic-token-value").unwrap();
        let sealed = seal::seal(&public, &aad, &plain).unwrap();
        body.shares[0].sealed_sha256 = hex_encode(&sha256(&sealed));
        let package = Package {
            format: PACKAGE_FORMAT.to_string(),
            credential: body.to_signed(&owner).unwrap(),
            issuer_sign_key: hex_encode(&owner.sign_public()),
            issuer_enc_key: hex_encode(owner.enc_public().as_bytes()),
            shares: vec![SealedShare {
                id: "sh_one".to_string(),
                sealed: hex_encode(&sealed),
            }],
        };
        let text = package.to_text().unwrap();
        let read = Package::parse(&text).unwrap();
        let (field, value) = read.open_share(&body, &body.shares[0], &seed).unwrap();
        assert_eq!(field, "token");
        assert_eq!(value.as_str(), "synthetic-token-value");
    }

    #[test]
    fn a_swapped_blob_is_refused_even_though_it_would_open() {
        let owner = DeviceKeys::generate().unwrap();
        let seed = random_array::<32>().unwrap();
        let public = DeviceKeys::from_seeds(&seed, &seed).unwrap().enc_public();
        let body = crate::credential::tests::sample(&owner);
        let aad = seal::share_aad(&body.id, "sh_one", &body.workload);
        let plain = share_plaintext("token", "attacker-chosen").unwrap();
        let sealed = seal::seal(&public, &aad, &plain).unwrap();
        // The credential's hash is the sample's placeholder, not this blob's.
        let package = Package {
            format: PACKAGE_FORMAT.to_string(),
            credential: body.to_signed(&owner).unwrap(),
            issuer_sign_key: hex_encode(&owner.sign_public()),
            issuer_enc_key: hex_encode(owner.enc_public().as_bytes()),
            shares: vec![SealedShare {
                id: "sh_one".to_string(),
                sealed: hex_encode(&sealed),
            }],
        };
        assert!(package.open_share(&body, &body.shares[0], &seed).is_err());
    }
}
