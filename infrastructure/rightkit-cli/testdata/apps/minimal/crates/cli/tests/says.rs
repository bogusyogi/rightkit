use std::process::Command;

#[test]
fn the_program_greets_its_argument() {
    let out = Command::new(env!("CARGO_BIN_EXE_minimal"))
        .arg("gate")
        .output()
        .expect("the program runs");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hello, gate");
}
