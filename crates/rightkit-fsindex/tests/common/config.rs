use rightkit_fsindex::Config;
use std::path::Path;
use std::time::Duration;

/// Opening an index probes `$HOME/Library/{Safari,Mail,Messages}` for Full Disk Access, so this
/// process's `HOME` is a scratch folder.
fn scratch_home() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| {
        let home = std::env::temp_dir().join(format!("rk-fsindex-home-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("a scratch home");
        std::env::set_var("HOME", home);
    });
}

pub fn config(root: &Path) -> Config {
    scratch_home();
    let mut c = Config::new(vec![root.to_path_buf()]);
    c.home_dirs = Some(Vec::new());
    c.watch_latency = Duration::from_millis(20);
    c.change_coalesce = Duration::from_millis(100);
    // The re-list gate has its own tests; the general suite keeps the ungated timing.
    c.relist_min_interval = Duration::ZERO;
    // Likewise the rescan cooldown: a kernel drop under parallel test load must repair at once.
    c.rescan_cooldown = Duration::ZERO;
    // And the relist budget: bursty test churn must relist at once.
    c.relist_budget = None;
    c
}
