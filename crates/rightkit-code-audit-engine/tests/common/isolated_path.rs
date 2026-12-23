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
    });
}
