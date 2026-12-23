use rightkit_fsindex::Config;
use std::path::Path;

pub fn static_config(root: &Path) -> Config {
    let mut c = crate::config::config(root);
    c.watch = false;
    c
}
