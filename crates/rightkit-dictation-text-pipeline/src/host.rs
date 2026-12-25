//! A host's start-up wiring: every `configure_*` call the pipeline needs, in order.

use std::path::PathBuf;

use rightkit_text_polish::text_pipeline::BrandHomophones;

use crate::l3_cleanup::{configure_wire_identity, WireIdentity};
use crate::settings::{configure_disk_settings, DiskSettingsOptions};
use crate::text_polish::configure_brand_homophones;
use crate::vocabulary::{configure_product_terms, ProductTerms};

/// The values a host supplies.
pub struct HostSetup {
    pub app_data_root: PathBuf,
    pub app_data_dir_name: &'static str,
    pub disk_settings: DiskSettingsOptions,
    pub product_terms: ProductTerms,
    pub wire_identity: WireIdentity,
    pub brand_homophones: BrandHomophones<'static>,
}

/// Call once at start-up, before the pipeline is used. A repeat with the same data root keeps the
/// first values.
///
/// # Panics
///
/// When another data root is already installed.
pub fn configure(setup: HostSetup) {
    assert!(
        rightkit_dictation_core::app_paths::set_app_data_root(setup.app_data_root),
        "the shared text pipeline already has a different app data root"
    );
    rightkit_dictation_core::app_paths::configure_app_data_dir_name(setup.app_data_dir_name);
    configure_disk_settings(setup.disk_settings);
    configure_product_terms(setup.product_terms);
    configure_wire_identity(setup.wire_identity);
    configure_brand_homophones(setup.brand_homophones);
    // The payload switch starts off: what an earlier run or version kept goes now.
    crate::l3_cleanup::remove_payload_log();
}
