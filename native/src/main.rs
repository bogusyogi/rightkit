fn main() {
    println!("rust:live");
}

#[test]
fn required_test() {
    let mode = std::fs::read_to_string("mode.txt").unwrap();
    assert_eq!(mode.trim(), "pass");
    println!("LIVE_REQUIRED_RUST_TEST");
}
