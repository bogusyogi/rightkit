//! Tauri commands over `rightkit_daemon::loopback::session_stream` (`daemon-stream` feature): the
//! webview subscribes to a session and receives its events and stream status as Tauri events.
//!
//! The app manages one [`StreamTransportRegistry`], makes connections with
//! [`connect_stream_transport`] (from its own command, which knows the daemon's address and token)
//! and lists the `stream_transport_*` commands in its invoke handler.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

pub use rightkit_daemon::loopback::session_stream::ReplayCursor;
use rightkit_daemon::loopback::session_stream::{
    stream_status, SequencedEvent, StreamOptions, StreamTransport,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Runtime, State};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransportDelivery {
    subscription_id: String,
    event: SequencedEvent,
}

/// The host's names for the stream and for the bridge to its webview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamBridgeNames {
    /// Names of the stream requests and subscription threads.
    pub stream: StreamOptions,
    /// Tauri event a daemon event is emitted as.
    pub event: String,
    /// Tauri event a stream status is emitted as.
    pub status_event: String,
    /// Name of the thread that forwards one subscription.
    pub bridge_thread: String,
}

/// The connections of one app.
pub struct StreamTransportRegistry {
    names: StreamBridgeNames,
    clients: Mutex<HashMap<String, Arc<StreamTransport>>>,
    next_id: AtomicU64,
}

impl StreamTransportRegistry {
    /// An empty registry that uses `names`.
    pub fn new(names: StreamBridgeNames) -> Self {
        Self {
            names,
            clients: Mutex::default(),
            next_id: AtomicU64::new(0),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<StreamTransport>>> {
        self.clients.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn insert(&self, transport: StreamTransport) -> String {
        let id = format!(
            "stream-{}",
            self.next_id.fetch_add(1, Ordering::Relaxed) + 1
        );
        self.lock().insert(id.clone(), Arc::new(transport));
        id
    }

    fn client(&self, id: &str) -> Result<Arc<StreamTransport>, String> {
        self.lock()
            .get(id)
            .cloned()
            .ok_or_else(|| format!("unknown stream transport {id}"))
    }
}

/// Make a connection and return its id.
///
/// # Errors
///
/// The message of the transport error.
pub fn connect_stream_transport(
    registry: &StreamTransportRegistry,
    address: &str,
    token: String,
    resume_from: Vec<ReplayCursor>,
) -> Result<String, String> {
    let transport = StreamTransport::connect(&registry.names.stream, address, token, resume_from)
        .map_err(|error| error.to_string())?;
    Ok(registry.insert(transport))
}

/// Define, in the calling module, the `stream_transport_connect` command over the app's
/// [`DaemonHost`](crate::daemon_host::DaemonHost) `host` (feature `daemon-host`): it connects to the
/// daemon that host started or adopted.
#[macro_export]
macro_rules! stream_transport_connect_command {
    ($host:expr $(,)?) => {
        #[::tauri::command]
        pub fn stream_transport_connect(
            registry: ::tauri::State<'_, $crate::daemon_stream::StreamTransportRegistry>,
            resume_from: ::std::vec::Vec<$crate::daemon_stream::ReplayCursor>,
        ) -> ::std::result::Result<::std::string::String, ::std::string::String> {
            let info = $host.require_connection("the daemon is not running")?;
            $crate::daemon_stream::connect_stream_transport(
                &registry,
                &info.url,
                info.token,
                resume_from,
            )
        }
    };
}

/// Subscribe to a session and forward what it delivers to the webview.
#[tauri::command]
pub fn stream_transport_subscribe<R: Runtime>(
    app: AppHandle<R>,
    registry: State<'_, StreamTransportRegistry>,
    connection_id: String,
    session_id: String,
    runtime_id: String,
) -> Result<(), String> {
    let transport = registry.client(&connection_id)?;
    let receiver = transport.subscribe(&session_id, &runtime_id);
    let subscription_id = format!("{connection_id}:{session_id}:{runtime_id}");
    let event_name = registry.names.event.clone();
    let status_name = registry.names.status_event.clone();
    thread::Builder::new()
        .name(registry.names.bridge_thread.clone())
        .spawn(move || {
            while let Ok(event) = receiver.recv() {
                let emitted = match stream_status(&event) {
                    Some(status) => app.emit(&status_name, status),
                    None => app.emit(
                        &event_name,
                        TransportDelivery {
                            subscription_id: subscription_id.clone(),
                            event,
                        },
                    ),
                };
                if emitted.is_err() {
                    break;
                }
            }
        })
        .map_err(|error| format!("could not start stream bridge: {error}"))?;
    Ok(())
}

/// Stop one subscription.
#[tauri::command]
pub fn stream_transport_unsubscribe(
    registry: State<'_, StreamTransportRegistry>,
    connection_id: String,
    session_id: String,
    runtime_id: String,
) -> Result<(), String> {
    registry
        .client(&connection_id)?
        .unsubscribe(&session_id, &runtime_id);
    Ok(())
}

/// The cursors of a connection, to resume a later one from.
#[tauri::command]
pub fn stream_transport_last_sequences(
    registry: State<'_, StreamTransportRegistry>,
    connection_id: String,
) -> Result<Vec<ReplayCursor>, String> {
    Ok(registry.client(&connection_id)?.last_sequences())
}

/// Raise a cursor for events the webview read another way.
#[tauri::command]
pub fn stream_transport_advance_cursor(
    registry: State<'_, StreamTransportRegistry>,
    connection_id: String,
    session_id: String,
    runtime_id: String,
    sequence: u64,
) -> Result<(), String> {
    registry
        .client(&connection_id)?
        .advance_cursor(&session_id, &runtime_id, sequence);
    Ok(())
}

/// Drop a connection and cancel its subscriptions.
#[tauri::command]
pub fn stream_transport_disconnect(
    registry: State<'_, StreamTransportRegistry>,
    connection_id: String,
) -> Result<(), String> {
    let transport = registry.lock().remove(&connection_id);
    if let Some(transport) = transport {
        transport.shutdown();
    }
    Ok(())
}
