//! The licence configuration the desktop shell and the headless engine share.
//!
//! `rightkit-license` owns the licence lifecycle, the stored record and the verification; this
//! module holds only what both processes must agree on so that they open the same record: the
//! credential namespace and the licence directory. The names are [`crate::host::LicenceNames`].

use crate::host::host;

/// The licence directory: the operation lock, the rotation locks and the anti-rollback ledger of
/// `rightkit-license`. Every process of the app derives the same one.
pub fn license_dir() -> std::path::PathBuf {
    crate::app_data_root().join("license")
}

/// The app's credential store: the licence record and the device id live in this namespace. In an
/// isolated process every operation on it fails and the OS store is not touched.
pub fn credential_store() -> Result<rightkit_credentials::Store, String> {
    let namespace = rightkit_credentials::Namespace::new(host().licence.credential_service)
        .map_err(|error| error.to_string())?;
    let isolated = crate::paths::isolated_root().is_some();
    Ok(rightkit_credentials::Store::open(
        rightkit_credentials::Config::new(namespace)
            .guard_when(isolated, rightkit_credentials::GuardMode::Deny),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_licence_directory_sits_under_the_app_data_root() {
        crate::tests::install_for_tests();
        assert!(license_dir().starts_with(crate::app_data_root()));
        assert_eq!(
            license_dir().file_name().and_then(|n| n.to_str()),
            Some("license")
        );
    }
}
