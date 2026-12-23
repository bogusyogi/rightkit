mod common;

use common::Scratch;
use rightkit_record::{BundleReader, Code};

#[test]
fn a_bundle_without_a_clock_map_is_not_a_bundle() {
    let scratch = Scratch::new("reader-noclock");
    let out = scratch.bundle("missing");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("hashes.json"), b"{}").unwrap();
    assert_eq!(
        BundleReader::open(&out).err().unwrap().code,
        Code::NotBundle
    );
}
