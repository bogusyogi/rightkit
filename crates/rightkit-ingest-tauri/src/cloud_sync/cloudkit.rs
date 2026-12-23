//! `cloud_sync::cloudkit` — the macOS CloudKit transport: `rightkit-sync`'s
//! `CloudKitHelper`, a long-lived child process speaking the line-JSON
//! `rightkit-sync-helper/1` protocol, over the signed Swift
//! `rightkit-cloudkit-helper` (RightKit `swift/RightKitCloudKitHelper`). The
//! helper is the same `RightKitCloudSync` transport the iPhone app uses, so
//! the wire records stay identical on both sides.
//!
//! The sync worker itself runs in the engine (#27); this transport answers the
//! calls the engine posts over IPC (see `transport`).
//!
//! The helper needs signing and provisioning (the iCloud container entitlement
//! for the app's iCloud container), which dev builds do not have.
//! When the helper binary is not shipped next to the app, or cannot start, the
//! sync state is an honest `Unavailable` with a user-facing reason; nothing
//! else changes and no network is touched.
//!
//! PACKAGING (not done here; see the return notes of the port): the helper must
//! be built, packaged as a signed `.app` bundle with the iCloud entitlements and
//! an embedded provisioning profile, and placed at [`helper_path`]'s location —
//! or that one function changed to match wherever packaging puts it.

use std::path::PathBuf;
use std::sync::Arc;

use rightkit_ingest_protocol::host::host;
use rightkit_sync::helper::{CloudKitHelper, HelperConfig};
use rightkit_sync::{AuthProvider, Backend, SyncObserver};

use super::transport::LocalTransport;

/// Helper diagnostics -> `tracing`.
struct TracingObserver;

impl SyncObserver for TracingObserver {
    fn event(&self, name: &'static str, detail: &str) {
        tracing::info!(target: "rightkit_ingest_tauri::cloud_sync", event = name, detail = detail, "sync event");
    }
}

/// Helper bundle inside the app: `Contents/Helpers/<bundle>/Contents/MacOS/<binary>`.
const HELPER_BINARY: &str = "rightkit-cloudkit-helper";

/// User-facing reason when the helper is not part of this build.
pub const HELPER_MISSING_REASON: &str = "iCloud sync needs a CloudKit-enabled build — this \
     build does not include the signed iCloud sync helper";

/// Where the packaged helper executable is expected, if present.
pub fn helper_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // <App>.app/Contents/MacOS/<exe>  ->  <App>.app/Contents
    let contents = exe.parent()?.parent()?;
    let path = contents
        .join("Helpers")
        .join(crate::shell_config::config().cloudkit_helper_bundle)
        .join("Contents")
        .join("MacOS")
        .join(HELPER_BINARY);
    path.is_file().then_some(path)
}

/// Production transport for macOS: the CloudKit helper when it ships with this
/// build, else an unavailable transport. The helper process is only spawned by
/// the first request of the first sync pass, never at construction.
pub fn helper_transport() -> LocalTransport {
    let Some(path) = helper_path() else {
        return LocalTransport::unavailable(HELPER_MISSING_REASON);
    };
    let observer: Arc<dyn SyncObserver> = Arc::new(TracingObserver);
    let helper = CloudKitHelper::new(
        HelperConfig::new(path).cloudkit(
            host().cloud.container,
            host().cloud.zone,
            host().cloud.subscription,
        ),
        observer,
    );
    let backend: Arc<dyn Backend> = Arc::new(helper.backend());
    let auth: Arc<dyn AuthProvider> = Arc::new(helper.auth());
    let stopper = helper.clone();
    LocalTransport::live(backend, auth, Arc::new(move || stopper.shutdown()))
}
