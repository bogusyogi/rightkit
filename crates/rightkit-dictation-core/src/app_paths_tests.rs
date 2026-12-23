use super::*;

/// The folder name these tests configure; no host has configured one in a unit-test binary.
const NAME: &str = "RightKitDictationTest";

/// The resolved production path must equal the literal the three former copies produced.
#[test]
fn production_root_equals_the_former_literal() {
    configure_app_data_dir_name(NAME);
    let expected = {
        // rightkit-fs 0.4.7 takes the AppData folder from the account token, never
        // %LOCALAPPDATA% (which a redirected profile or launcher can change), so the expectation
        // comes from the account profile too.
        #[cfg(target_os = "windows")]
        {
            rightkit_fs::app_dirs::account_home()
                .expect("account home")
                .join("AppData")
                .join("Local")
                .join(NAME)
        }
        // rightkit-fs 0.4.7 resolves from the account database (passwd home), never $HOME or
        // $XDG_DATA_HOME, so the expectation does too.
        #[cfg(target_os = "macos")]
        {
            rightkit_fs::app_dirs::account_home()
                .expect("account home")
                .join("Library")
                .join("Application Support")
                .join(NAME)
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            rightkit_fs::app_dirs::account_home()
                .expect("account home")
                .join(".local")
                .join("share")
                .join(NAME)
        }
    };
    assert_eq!(production_data_root(), expected);
}
