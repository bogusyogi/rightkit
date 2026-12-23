//! Printing the current webview (Orthic-Labs/rightkit#386).
//!
//! Mechanism: host `commands/print.rs`. On Windows the system print dialog cannot preview WebView2
//! content, so the default is WebView2's own in-app print preview (`ICoreWebView2_16::ShowPrintUI`
//! with the browser kind). On macOS the webview's own print operation runs (WKWebView shows the
//! system print panel, macOS 11 and later). Other platforms answer `Unsupported`. Print CSS in the
//! page owns header suppression and page layout.
//!
//! This is what the app calls from its own Ctrl/Cmd+P handler once
//! `Hardening::disable_browser_accelerators` has turned the engine's built-in print key off.

use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, Runtime, WebviewWindow, Wry};

use crate::windows::WindowSpec;
use crate::ShellError;

/// Emitted by [`rk_shell_print`] when WebView2 refuses the print UI after the call has returned
/// (the payload is the error text). Windows only.
pub const EVENT_PRINT_ERROR: &str = "rightkit-shell://print-error";

/// Which print UI to show on Windows. Other platforms always use the system panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum PrintUi {
    /// WebView2's in-app print preview (the default).
    #[default]
    Browser,
    /// The Windows system print dialog (no preview of WebView2 content).
    System,
}

/// Show the print UI for `window`'s webview. On Windows the call is dispatched to the webview's
/// thread and its outcome is not returned (`Err` means the webview could not be reached); a failure
/// inside WebView2 is written to stderr as `rightkit-tauri-shell: print UI failed: ...`. Use
/// [`show_print_ui_with`] to receive it. `Err(Unsupported)` off Windows and macOS.
pub fn show_print_ui<R: Runtime>(window: &WebviewWindow<R>, ui: PrintUi) -> Result<(), ShellError> {
    show_print_ui_with(window, ui, |error| {
        eprintln!("rightkit-tauri-shell: print UI failed: {error}")
    })
}

/// Like [`show_print_ui`], with `on_error` called (on the webview's thread) when WebView2 refuses.
pub fn show_print_ui_with<R: Runtime>(
    window: &WebviewWindow<R>,
    ui: PrintUi,
    on_error: impl FnOnce(String) + Send + 'static,
) -> Result<(), ShellError> {
    #[cfg(windows)]
    {
        use crate::winapi::webview2_com::Microsoft::Web::WebView2::Win32::{
            ICoreWebView2_16, COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER,
            COREWEBVIEW2_PRINT_DIALOG_KIND_SYSTEM,
        };
        use crate::winapi::windows::core::Interface;

        let kind = match ui {
            PrintUi::Browser => COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER,
            PrintUi::System => COREWEBVIEW2_PRINT_DIALOG_KIND_SYSTEM,
        };
        window
            .with_webview(move |webview| {
                // SAFETY: Tauri hands over the live controller; used only inside this call.
                let result = unsafe {
                    webview.controller().CoreWebView2().and_then(|core| {
                        let printable: ICoreWebView2_16 = core.cast()?;
                        printable.ShowPrintUI(kind)
                    })
                };
                if let Err(error) = result {
                    on_error(format!("{error:?}"));
                }
            })
            .map_err(|e| ShellError::Other(format!("webview unavailable: {e}")))
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (ui, on_error);
        window
            .print()
            .map_err(|e| ShellError::Other(format!("print failed: {e}")))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (window, ui, on_error);
        Err(ShellError::Unsupported(
            "printing is supported on Windows and macOS only".into(),
        ))
    }
}

/// Print the calling window's webview. `ui` picks the Windows print UI (default: the in-app
/// preview) and is ignored on macOS. A WebView2 refusal after dispatch arrives as the
/// [`EVENT_PRINT_ERROR`] event.
#[tauri::command]
pub fn rk_shell_print(
    webview: tauri::Webview<Wry>,
    ui: Option<PrintUi>,
    window: WebviewWindow<Wry>,
) -> Result<(), ShellError> {
    crate::commands::guard_command(&webview, "rk_shell_print")?;
    let app = window.app_handle().clone();
    show_print_ui_with(&window, ui.unwrap_or_default(), move |error| {
        let _ = app.emit(EVENT_PRINT_ERROR, error);
    })
}

/// The markup a print-preview window prints, handed over once.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintPreviewPayload {
    pub html: String,
    pub shadow_html: Option<String>,
    #[serde(default)]
    pub wait_for_markdown_images: bool,
}

/// The window [`open_print_preview`] creates. It is smaller than its parent by the two insets.
#[derive(Debug, Clone, PartialEq)]
pub struct PrintPreviewWindow {
    pub label: String,
    pub title: String,
    /// App-relative page that takes the payload, prints and shows itself.
    pub path: String,
    pub width_inset: f64,
    pub height_inset: f64,
}

impl Default for PrintPreviewWindow {
    fn default() -> Self {
        Self {
            label: "print-preview".into(),
            title: "Print".into(),
            path: "index.html?print-preview=1".into(),
            width_inset: 96.0,
            height_inset: 112.0,
        }
    }
}

/// A modal child of `parent_label`, hidden until its page shows itself, carrying `payload`.
/// `parent_size` is the parent's inner size in logical pixels.
pub fn print_preview_spec(
    preview: &PrintPreviewWindow,
    parent_label: &str,
    parent_size: (f64, f64),
    payload: &PrintPreviewPayload,
) -> Result<WindowSpec, String> {
    Ok(WindowSpec {
        label: preview.label.clone(),
        title: Some(preview.title.clone()),
        path: Some(preview.path.clone()),
        width: Some((parent_size.0 - preview.width_inset).max(1.0)),
        height: Some((parent_size.1 - preview.height_inset).max(1.0)),
        center: Some(true),
        decorations: Some(true),
        resizable: Some(true),
        skip_taskbar: Some(true),
        shadow: Some(true),
        visible: Some(false),
        modal: Some(true),
        parent: Some(parent_label.to_owned()),
        payload: Some(serde_json::to_value(payload).map_err(|error| error.to_string())?),
        ..WindowSpec::default()
    })
}

/// Windows: open the preview over `parent`, replacing one already open. The parent stays disabled
/// until the preview is destroyed. The preview page's host reads its markup with
/// [`take_print_preview`]. Answers `false` on other platforms, where the caller prints in place.
/// Needs the installed shell.
pub async fn open_print_preview(
    parent: WebviewWindow<Wry>,
    preview: PrintPreviewWindow,
    payload: PrintPreviewPayload,
) -> Result<bool, String> {
    #[cfg(not(windows))]
    {
        let _ = (parent, preview, payload);
        Ok(false)
    }

    #[cfg(windows)]
    {
        let (sender, mut receiver) = tauri::async_runtime::channel(1);
        let app = parent.app_handle().clone();
        let dispatcher = app.clone();
        dispatcher
            .run_on_main_thread(move || {
                let result = create_print_preview(&app, &parent, &preview, &payload);
                if sender.blocking_send(result).is_err() {
                    eprintln!("rightkit-tauri-shell: print preview result was not received");
                }
            })
            .map_err(|error| error.to_string())?;

        receiver
            .recv()
            .await
            .ok_or_else(|| "Print preview window creation was interrupted".to_string())?
    }
}

#[cfg(windows)]
fn create_print_preview(
    app: &tauri::AppHandle<Wry>,
    parent: &WebviewWindow<Wry>,
    preview: &PrintPreviewWindow,
    payload: &PrintPreviewPayload,
) -> Result<bool, String> {
    // `windows::open` reveals an existing window of the same label, so drop it first.
    if let Some(existing) = app.get_webview_window(&preview.label) {
        existing.destroy().map_err(|error| error.to_string())?;
    }
    let scale = parent.scale_factor().map_err(|error| error.to_string())?;
    let size = parent
        .inner_size()
        .map_err(|error| error.to_string())?
        .to_logical::<f64>(scale);
    let spec = print_preview_spec(preview, parent.label(), (size.width, size.height), payload)?;
    let discard = || {
        let _ = take_print_preview(app, &preview.label);
    };
    let child = match crate::windows::open(app, &spec).map(|label| app.get_webview_window(&label)) {
        Ok(Some(child)) => child,
        Ok(None) => {
            discard();
            return Err("Print preview window was not created".to_string());
        }
        Err(error) => {
            discard();
            return Err(error);
        }
    };
    // `open` ignores a failure to disable the parent; a preview that is not modal is refused.
    if let Err(error) = parent.set_enabled(false) {
        let _ = child.destroy();
        discard();
        return Err(error.to_string());
    }
    // Hand focus back while the preview still exists: once it is gone, Windows activates whatever
    // window comes next, which can belong to another app.
    let owner = parent.clone();
    child.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::CloseRequested { .. }) {
            let _ = owner.set_enabled(true);
            let _ = owner.set_focus();
        }
    });
    Ok(true)
}

/// Take the payload waiting for the window `label` (pass the caller's own). It is returned once.
pub fn take_print_preview(
    app: &tauri::AppHandle<Wry>,
    label: &str,
) -> Result<PrintPreviewPayload, String> {
    let value = app.try_state::<crate::ShellState>().and_then(|state| {
        state
            .payloads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(label)
    });
    value
        .and_then(|value| serde_json::from_value(value).ok())
        .ok_or_else(|| "Print preview payload is unavailable".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn print_ui_parses_kebab_case_and_refuses_unknown_values() {
        let ui: PrintUi = serde_json::from_str("\"system\"").unwrap();
        assert_eq!(ui, PrintUi::System);
        let ui: PrintUi = serde_json::from_str("\"browser\"").unwrap();
        assert_eq!(ui, PrintUi::Browser);
        assert!(serde_json::from_str::<PrintUi>("\"pdf\"").is_err());
    }
}

#[cfg(test)]
mod preview_spec_tests {
    use super::*;

    fn payload() -> PrintPreviewPayload {
        PrintPreviewPayload {
            html: "<p>x</p>".into(),
            shadow_html: None,
            wait_for_markdown_images: true,
        }
    }

    #[test]
    fn the_preview_is_a_hidden_modal_child_sized_inside_its_parent() {
        let spec = print_preview_spec(
            &PrintPreviewWindow::default(),
            "main",
            (1000.0, 700.0),
            &payload(),
        )
        .expect("spec");
        assert_eq!((spec.width, spec.height), (Some(904.0), Some(588.0)));
        assert_eq!(spec.parent.as_deref(), Some("main"));
        assert_eq!(spec.modal, Some(true));
        assert_eq!(spec.visible, Some(false));
        let carried: PrintPreviewPayload =
            serde_json::from_value(spec.payload.expect("payload")).expect("payload shape");
        assert_eq!(carried, payload());
    }

    #[test]
    fn a_tiny_parent_still_gets_a_positive_size() {
        let spec = print_preview_spec(
            &PrintPreviewWindow::default(),
            "main",
            (10.0, 10.0),
            &payload(),
        )
        .expect("spec");
        assert_eq!((spec.width, spec.height), (Some(1.0), Some(1.0)));
    }

    #[test]
    fn the_payload_keeps_its_wire_names_and_defaults() {
        let parsed: PrintPreviewPayload =
            serde_json::from_str(r#"{"html":"a","shadowHtml":"b"}"#).expect("parse");
        assert_eq!(parsed.shadow_html.as_deref(), Some("b"));
        assert!(!parsed.wait_for_markdown_images);
        assert!(serde_json::from_str::<PrintPreviewPayload>(r#"{"shadowHtml":null}"#).is_err());
    }
}
