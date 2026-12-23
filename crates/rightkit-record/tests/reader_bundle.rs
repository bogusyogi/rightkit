mod common;

use common::Scratch;
use rightkit_record::{BundleReader, Code, VerifyOptions};

#[test]
fn a_missing_bundle_directory_is_not_found_for_open_complete() {
    let scratch = Scratch::new("oc-missing");
    let err = BundleReader::open_complete(&scratch.bundle("absent"), &VerifyOptions::default())
        .unwrap_err();
    assert_eq!(err.code, Code::NotFound, "{err}");
}
