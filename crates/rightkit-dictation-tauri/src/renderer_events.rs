//! Tauri glue over [`crate::renderer_routes`] (feature `tauri`): fail-closed delivery of an event
//! emitted from Rust to the webview windows its route manifest names, and the conversion of Tauri's
//! native drag and drop event into the renderer payload.
//!
//! The manifest rules, the encoded dispatch script and the delivery loop are
//! [`crate::renderer_routes`]. The host supplies its manifest text, schema version, allowed window
//! labels and the `CustomEvent` name its renderer listens for; nothing here names a product, a
//! window or an event.

use std::sync::OnceLock;

use serde::Serialize;
use tauri::{Listener, Manager, Runtime};

use crate::renderer_routes::{self as routes, NativeDragDropPayload, NativeDragDropPosition};

fn drag_drop_position(position: &tauri::PhysicalPosition<f64>) -> NativeDragDropPosition {
    NativeDragDropPosition {
        x: position.x,
        y: position.y,
    }
}

/// Converts Tauri's native drag/drop event into the renderer payload shape its
/// JavaScript convenience API previously produced.
pub fn native_drag_drop_payload(event: &tauri::DragDropEvent) -> Option<NativeDragDropPayload> {
    match event {
        tauri::DragDropEvent::Enter { paths, position } => Some(NativeDragDropPayload::Enter {
            paths: routes::drag_drop_paths(paths),
            position: drag_drop_position(position),
        }),
        tauri::DragDropEvent::Over { position } => Some(NativeDragDropPayload::Over {
            position: drag_drop_position(position),
        }),
        tauri::DragDropEvent::Drop { paths, position } => Some(NativeDragDropPayload::Drop {
            paths: routes::drag_drop_paths(paths),
            position: drag_drop_position(position),
        }),
        tauri::DragDropEvent::Leave => Some(NativeDragDropPayload::Leave),
        _ => None,
    }
}

/// Hand a native drag/drop event to `emit` as its renderer payload; an emit failure is logged.
pub fn forward_drag_drop(
    event: &tauri::DragDropEvent,
    emit: impl FnOnce(&NativeDragDropPayload) -> Result<(), String>,
    sink: fn(&str, &str),
) {
    if let Some(payload) = native_drag_drop_payload(event) {
        if let Err(error) = emit(&payload) {
            sink("native_drag_drop_emit_error", &error);
        }
    }
}

/// The page hears native events only through the renderer router: each time `event` is raised
/// natively, send it on through `emit`. A payload that is not JSON, or an emit that fails, is
/// logged as `error_event`.
pub fn forward_native_event<R: Runtime>(
    app: &tauri::AppHandle<R>,
    event: &'static str,
    emit: fn(&tauri::AppHandle<R>, &str, &serde_json::Value) -> Result<(), String>,
    error_event: &'static str,
    sink: fn(&str, &str),
) {
    let target = app.clone();
    app.listen_any(event, move |raised| {
        let sent = serde_json::from_str::<serde_json::Value>(raised.payload())
            .map_err(|error| error.to_string())
            .and_then(|payload| emit(&target, event, &payload));
        if let Err(error) = sent {
            sink(error_event, &error);
        }
    });
}

/// A host's renderer-event router: its route manifest, parsed once and kept. Declare it as a
/// `static` and call [`RendererEvents::emit`].
pub struct RendererEvents {
    manifest_json: &'static str,
    schema_version: u32,
    allowed_targets: &'static [&'static str],
    channel: &'static str,
    manifest: OnceLock<Result<routes::RouteManifest, String>>,
}

impl RendererEvents {
    /// `manifest_json` is the route manifest text, `schema_version` the version this host
    /// supports, `allowed_targets` the window labels it may route to and `channel` the
    /// `CustomEvent` name its renderer listens for.
    pub const fn new(
        manifest_json: &'static str,
        schema_version: u32,
        allowed_targets: &'static [&'static str],
        channel: &'static str,
    ) -> Self {
        Self {
            manifest_json,
            schema_version,
            allowed_targets,
            channel,
            manifest: OnceLock::new(),
        }
    }

    fn manifest(&self) -> Result<&routes::RouteManifest, String> {
        let parsed = self.manifest.get_or_init(|| {
            routes::RouteManifest::parse(
                self.manifest_json,
                self.schema_version,
                self.allowed_targets,
            )
        });
        match parsed {
            Ok(manifest) => Ok(manifest),
            Err(error) => Err(error.clone()),
        }
    }

    /// Delivers a known renderer event only to the exact webview windows in the route manifest.
    /// A missing target window is intentionally a benign no-op; an event the manifest does not
    /// know is an error.
    pub fn emit<R, S>(
        &self,
        app: &tauri::AppHandle<R>,
        event: &str,
        payload: &S,
    ) -> Result<(), String>
    where
        R: Runtime,
        S: Serialize + ?Sized,
    {
        let targets = self.manifest()?.targets(event)?;
        let script = routes::eval_script(self.channel, event, payload)?;
        routes::deliver_to_targets(targets, |target| {
            let Some(window) = app.get_webview_window(target) else {
                return Ok(());
            };
            window.eval(&script).map_err(|error| {
                format!("failed to deliver renderer event {event:?} to {target:?}: {error}")
            })
        })
    }
}

impl RendererEvents {
    /// Emit `event` on the main thread, for a call from an input-hook thread (the renderer is
    /// addressed from the main thread). `Ok` means only that the hop was scheduled
    /// (`schedule_failed=<error>` otherwise); once the emit has run, `complete` receives its actual
    /// result. `payload` must be owned because it crosses threads.
    pub fn emit_on_main_thread<R, S>(
        &'static self,
        app: &tauri::AppHandle<R>,
        event: &'static str,
        payload: S,
        complete: impl FnOnce(Result<(), String>) + Send + 'static,
    ) -> Result<(), String>
    where
        R: Runtime,
        S: Serialize + Send + 'static,
    {
        let handle = app.clone();
        app.run_on_main_thread(move || {
            complete(self.emit(&handle, event, &payload));
        })
        .map_err(|error| format!("schedule_failed={error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn native_drag_drop_payload_preserves_tauri_shape_for_all_variants() {
        fn payload(event: tauri::DragDropEvent) -> serde_json::Value {
            serde_json::to_value(
                native_drag_drop_payload(&event).expect("known Tauri drag-drop event"),
            )
            .expect("serializable native drag-drop payload")
        }

        assert_eq!(
            payload(tauri::DragDropEvent::Enter {
                paths: vec![PathBuf::from(r"C:\Audio\voice.m4a")],
                position: tauri::PhysicalPosition::new(12.5, 24.0),
            }),
            serde_json::json!({
                "type": "enter",
                "paths": [r"C:\Audio\voice.m4a"],
                "position": { "x": 12.5, "y": 24.0 },
            })
        );
        assert_eq!(
            payload(tauri::DragDropEvent::Over {
                position: tauri::PhysicalPosition::new(30.0, 40.5),
            }),
            serde_json::json!({
                "type": "over",
                "position": { "x": 30.0, "y": 40.5 },
            })
        );
        assert_eq!(
            payload(tauri::DragDropEvent::Drop {
                paths: vec![PathBuf::from("clip.wav"), PathBuf::from("movie.mov")],
                position: tauri::PhysicalPosition::new(50.0, 60.0),
            }),
            serde_json::json!({
                "type": "drop",
                "paths": ["clip.wav", "movie.mov"],
                "position": { "x": 50.0, "y": 60.0 },
            })
        );
        assert_eq!(
            payload(tauri::DragDropEvent::Leave),
            serde_json::json!({ "type": "leave" })
        );
    }
}
