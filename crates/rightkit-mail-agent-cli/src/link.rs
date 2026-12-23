//! The one link to the running app, over `rightkit-daemon`. The caller label is a
//! claim only; identity is the pairing key the app checks on every request.

use crate::AgentCliConfig;
use rightkit_daemon::{Client, ClientConfig, ConnectError, HostExpectation, ServiceError, Suite};
use rightkit_roots::mode;
use serde_json::{json, Value};
use std::time::Duration;

/// Every request is short; nothing here is long-lived.
pub const DEADLINE: Duration = Duration::from_secs(20);

pub trait Link {
    /// Is the app reachable? Connects and says hello; sends no request.
    fn probe(&self) -> Result<(), Box<ServiceError>>;
    /// One request. The frame is `{"key": <pairing key>, "params": <params>}`.
    fn call(&self, method: &str, key: &str, params: Value) -> Result<Value, Box<ServiceError>>;
}

pub struct ServiceLink<'a> {
    pub config: &'a AgentCliConfig,
}

/// Where the app hosts its services. `Suite::resolve` honours
/// `RIGHTKIT_SUITE_ROOT` and two legacy variables; whoever launches the client
/// could use them to point it at a fake service and receive the pairing key.
/// A release build therefore takes the per-user root from the OS and ignores
/// the environment (on Windows the known-folder API, not `LOCALAPPDATA`).
/// `connect` also sets
/// `ignore_env_overrides`, so an environment-derived suite is refused.
fn suite(app: &mode::AppId) -> Result<Suite, Box<ServiceError>> {
    let err = |m: String| Box::new(ServiceError::new("suite", m));
    // The client is always `Mode::Release`: the per-user root from the account database and no
    // environment selector.
    let decided = mode::Mode::Release;
    mode::roots(app, &decided)
        .map(|r| r.suite)
        .map_err(|e| err(e.to_string()))
}

/// The only hosts the client will talk to: the executables named by `stems` that ship beside it
/// (Windows: the same folder; macOS: the bundle's `Contents/MacOS/`, also when the client sits in
/// another bundle folder). Derived from `current_exe()` only; no path comes from the environment
/// or the arguments. The pairing key is sent only after the OS has shown the listener is one of
/// these.
fn host_expectation(stems: &[&str]) -> std::io::Result<HostExpectation> {
    let mut paths = Vec::new();
    let mut failure = None;
    for stem in stems {
        let name = format!("{stem}{}", std::env::consts::EXE_SUFFIX);
        let found = [
            HostExpectation::sibling_executable(&name),
            #[cfg(target_os = "macos")]
            HostExpectation::bundle_executable(&name),
        ];
        for result in found {
            match result {
                Ok(expect) => paths.extend(expect.executables().iter().cloned()),
                Err(e) => failure = Some(e),
            }
        }
    }
    if paths.is_empty() {
        return Err(failure.unwrap_or_else(|| std::io::Error::other("no host executable")));
    }
    Ok(HostExpectation::any_of(paths))
}

/// Connect only after the OS has shown that the listener is the installed app: the check runs
/// before the first byte, so the pairing key never reaches another program.
fn connect(host: &AgentCliConfig) -> Result<Client, Box<ServiceError>> {
    let config = ClientConfig::new(host.service, host.caller)
        .suite(suite(&host.app)?)
        .deadline(Some(DEADLINE))
        .ignore_env_overrides(true);
    let expect =
        host_expectation(host.host_stems).map_err(|e| ServiceError::new("host", e.to_string()))?;
    Client::connect_expecting(&config, &expect)
        .map_err(|e: ConnectError| Box::new(e.into_service_error()))
}

impl Link for ServiceLink<'_> {
    fn probe(&self) -> Result<(), Box<ServiceError>> {
        connect(self.config).map(|_| ())
    }
    fn call(&self, method: &str, key: &str, params: Value) -> Result<Value, Box<ServiceError>> {
        let client = connect(self.config)?;
        client
            .call(method, json!({"key": key, "params": params}))
            .map_err(Box::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pairing key goes only to the configured hosts: not to the app binary or any other.
    #[test]
    fn only_the_configured_host_stems_are_expected_hosts() {
        let expect =
            host_expectation(&["examplemail-core"]).expect("the test's own folder resolves");
        let names: Vec<String> = expect
            .executables()
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        let core = format!("examplemail-core{}", std::env::consts::EXE_SUFFIX);
        assert!(!names.is_empty());
        assert!(names.iter().all(|n| *n == core), "{names:?}");
        assert!(host_expectation(&[]).is_err());
    }
}
