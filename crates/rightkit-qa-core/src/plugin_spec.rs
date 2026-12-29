//! How to start an app's step plugin. The runner for it is `rightkit_qa::plugin`.
use std::path::PathBuf;
use std::time::Duration;

/// Longest the plugin may take to answer `hello`, unless the spec says otherwise.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(30);

/// How to start an app's plugin.
#[derive(Debug, Clone)]
pub struct PluginSpec {
    pub binary: PathBuf,
    pub args: Vec<String>,
    /// Added to the plugin's environment after the world's.
    pub env: Vec<(String, String)>,
    pub hello_timeout: Duration,
}

impl PluginSpec {
    pub fn new(binary: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
            args: Vec::new(),
            env: Vec::new(),
            hello_timeout: HELLO_TIMEOUT,
        }
    }
}
