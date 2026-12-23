// Tests here reach code that looks tools up on `PATH`. It is one empty folder, set once for the
// test binary and never restored, so no scanner of this computer can be found or started. Git is
// found at its system location and reads no user or system config.
pub fn set() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let empty = std::env::temp_dir().join(format!("legion-empty-path-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        std::env::set_var("PATH", empty);
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        std::env::set_var("GIT_CONFIG_GLOBAL", null);
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        // Caches and keys are written under the state root: not in the user's data folder. A test
        // file that names its own folder keeps it.
        if std::env::var_os("RIGHTKIT_STATE_ROOT").is_none() {
            let state =
                std::env::temp_dir().join(format!("legion-test-state-{}", std::process::id()));
            std::fs::create_dir_all(&state).unwrap();
            std::env::set_var("RIGHTKIT_STATE_ROOT", state.canonicalize().unwrap());
        }
    });
}
