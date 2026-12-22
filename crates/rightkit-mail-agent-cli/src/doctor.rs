//! Doctor report in the engine shape, built by `rightkit-doctor`. Reads the credential
//! store and connects to the app; sends no gate request, so it writes no audit row.

use crate::envelope::is_app_not_running;
use crate::keystore::KeySource;
use crate::link::Link;
use crate::AgentCliConfig;
use rightkit_doctor::report::{EngineReport, Identity};
use rightkit_doctor::row::Row;
use serde_json::{Map, Value};

pub use rightkit_doctor::row::is_ready;

pub const METHODS: [&str; 13] = [
    "accounts",
    "search",
    "thread",
    "labels",
    "draft",
    "label",
    "archive",
    "move",
    "attachment",
    "send",
    "forward",
    "delete",
    "approval",
];

pub fn report(
    config: &AgentCliConfig,
    keys: &dyn KeySource,
    link: &dyn Link,
    dry_run: bool,
) -> Value {
    let product = config.product_name;
    let (store, pairing) = match keys.pairing_key() {
        Ok(Some(_)) => (
            Row::ok("credential_store", true, "readable"),
            Row::ok("pairing", true, "a pairing key is stored"),
        ),
        Ok(None) => (
            Row::ok("credential_store", true, "readable"),
            Row::new(
                "pairing",
                true,
                "not_paired",
                format!("no pairing key; pair in {product} Settings, Agents"),
            ),
        ),
        Err(_) => (
            Row::failed("credential_store", true, "credential store unavailable"),
            Row::new(
                "pairing",
                true,
                "unknown",
                "could not read the credential store",
            ),
        ),
    };
    let app = match link.probe() {
        Ok(()) => Row::ok("app", true, format!("{product} is reachable")),
        Err(e) if is_app_not_running(&e) => Row::new(
            "app",
            true,
            "app_not_running",
            format!("{product} is not running"),
        ),
        Err(_) => Row::failed(
            "app",
            true,
            format!("{product} did not accept the connection"),
        ),
    };
    let identity = Identity::new(config.app.id(), config.binary_name, config.version);
    let mut capabilities = vec![("doctor".to_string(), 1)];
    capabilities.extend(METHODS.iter().map(|m| (m.to_string(), 1)));
    EngineReport {
        identity: &identity,
        capabilities,
        rows: vec![store, pairing, app],
        data_dir: None,
        resource_dir: None,
        dry_run,
        extra: Map::new(),
    }
    .build()
}
