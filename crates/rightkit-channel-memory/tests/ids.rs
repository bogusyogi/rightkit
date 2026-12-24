//! Stored ids and hashes are pinned to values computed outside this crate (`shasum -a 256` over the bytes named).

#![cfg(feature = "commands")]

use rightkit_channel_memory::ids::{derived_id, text_hash};

#[test]
fn a_derived_id_is_the_first_32_hex_digits_over_the_0x1f_joined_parts() {
    // printf 'v\x1fc\x1fa\x1flnk_1\x1f2026-01-02T03:04:05Z\x1f1\x1f1' | shasum -a 256
    let parts = ["v", "c", "a", "lnk_1", "2026-01-02T03:04:05Z", "1", "1"];
    assert_eq!(
        derived_id("vis_", &parts),
        "vis_7711cf2b6d0b0fb40bf6debebf58cad5"
    );
}

#[test]
fn a_text_hash_is_the_sha256_of_the_bytes_with_its_prefix() {
    assert_eq!(
        text_hash("hello"),
        "sha256:2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );
}
