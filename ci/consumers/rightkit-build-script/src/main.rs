use rightkit_build_script::{
    macos_swift_rpath_line, profile_name, windows_app_link_line, windows_bin_link_lines,
};

fn main() {
    assert_eq!(profile_name("/t/release/build/app-1/out", None), "release");
    assert_eq!(profile_name("", None), "unknown");
    assert!(windows_app_link_line().contains("Microsoft.Windows.Common-Controls"));
    assert_eq!(windows_bin_link_lines().len(), 2);
    assert!(macos_swift_rpath_line().ends_with("/usr/lib/swift"));
    println!("rightkit-build-script consumer: ok");
}
