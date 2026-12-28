#![cfg(unix)]

use std::path::PathBuf;
use std::process::Command;

const PROFILES: &str = "Profiles";

fn seen_with_home(home: &std::path::Path) -> PathBuf {
    let output = Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "print_home", "--nocapture"])
        .env("HOME", home)
        .output()
        .expect("child runs");
    let text = String::from_utf8(output.stdout).expect("utf-8");
    text.lines()
        .find_map(|line| {
            line.split_once("home=")
                .map(|(_, path)| PathBuf::from(path))
        })
        .expect("child printed a home")
}

#[test]
fn print_home() {
    let home = rightkit_fs::profile_home::profile_aware_home(PROFILES);
    println!("home={}", home.display());
}

#[test]
fn a_home_inside_the_profiles_folder_reads_as_the_account_home() {
    let account = rightkit_fs::account_home().expect("account home");
    let inside = account.join(PROFILES).join("second").join("home");
    assert_eq!(seen_with_home(&inside), account);
    assert_eq!(seen_with_home("/".as_ref()), account);
    let fixture = std::env::temp_dir().join(PROFILES).join("second");
    assert_eq!(seen_with_home(&fixture), fixture);
}
