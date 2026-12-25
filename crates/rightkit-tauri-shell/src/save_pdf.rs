//! Saving the current webview as a PDF file, with no print panel.
//!
//! The page is laid out by its print CSS, exactly as [`crate::print`] prints it. On macOS the
//! webview's own print operation runs with the "save" disposition; on Windows WebView2's
//! `PrintToPdf` writes the file. Other platforms answer `Unsupported`.
//!
//! The engine writes to a temporary file beside the destination. Only a finished PDF replaces the
//! destination, so a failed or cut-off save leaves an existing file as it was.
//!
//! There is no command here on purpose: the destination is a path to write, so the host checks it
//! against its own file grants before it calls [`save_webview_pdf`].

#[cfg(any(windows, target_os = "macos", test))]
use std::fs::File;
#[cfg(any(windows, target_os = "macos", test))]
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
#[cfg(any(windows, target_os = "macos"))]
use std::time::Duration;

use tauri::{Runtime, WebviewWindow};

use crate::broker::PathBroker;
use crate::ShellError;

/// Longest wait for the engine to finish the file.
#[cfg(any(windows, target_os = "macos"))]
const SAVE_TIMEOUT: Duration = Duration::from_secs(120);
#[cfg(target_os = "macos")]
const POLL: Duration = Duration::from_millis(100);

/// Page options. Paper is the system default (macOS) or Letter (WebView2 default) unless the page's
/// `@page` rule sets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PdfPageOptions {
    pub landscape: bool,
}

/// Writes `window`'s webview to `destination` as a PDF. Blocks until the file is complete, so call
/// it from a blocking worker, never from the main thread (the engine needs that thread to print).
pub fn save_webview_pdf<R: Runtime>(
    window: &WebviewWindow<R>,
    destination: &Path,
    options: PdfPageOptions,
) -> Result<(), ShellError> {
    let staged = staged_path(destination)?;
    let written = render(window, &staged, options).and_then(|()| {
        std::fs::rename(&staged, destination)
            .map_err(|e| ShellError::Other(format!("the PDF could not be saved: {e}")))
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    written
}

/// The canonical path to write when `target_path` is a granted save target (see
/// [`PathBroker::require_write_target`]) whose name ends in `.pdf`.
pub fn require_pdf_target(broker: &PathBroker, target_path: &str) -> Result<PathBuf, ShellError> {
    let target = PathBuf::from(broker.require_write_target(target_path)?);
    if !target
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
    {
        return Err(ShellError::Invalid(
            "Choose a file name that ends in .pdf".into(),
        ));
    }
    Ok(target)
}

/// [`save_webview_pdf`] to a path the person picked: checked with [`require_pdf_target`], then
/// recorded as written by the app. `Ok(Some(error))` means the PDF was saved but could not be
/// recorded. Blocks, like [`save_webview_pdf`].
pub fn save_webview_pdf_to_granted<R: Runtime>(
    window: &WebviewWindow<R>,
    broker: &PathBroker,
    target_path: &str,
    options: PdfPageOptions,
) -> Result<Option<ShellError>, ShellError> {
    let target = require_pdf_target(broker, target_path)?;
    save_webview_pdf(window, &target, options)?;
    Ok(broker.record_write_target(&target).err())
}

/// A new hidden name in the destination's own folder, so the final rename stays on one volume.
fn staged_path(destination: &Path) -> Result<PathBuf, ShellError> {
    let folder = destination.parent().filter(|p| p.is_dir());
    let name = destination.file_name().and_then(|n| n.to_str());
    let (Some(folder), Some(name)) = (folder, name) else {
        return Err(ShellError::Other(
            "the PDF needs a file name in an existing folder".into(),
        ));
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    Ok(folder.join(format!(".{name}.{}-{stamp}.tmp.pdf", std::process::id())))
}

/// Whether `path` holds a whole PDF: the header at the start and the end marker in the last bytes.
#[cfg(any(windows, target_os = "macos", test))]
fn is_complete_pdf(path: &Path) -> bool {
    let read = || -> std::io::Result<bool> {
        let mut file = File::open(path)?;
        let mut head = [0_u8; 5];
        file.read_exact(&mut head)?;
        let len = file.metadata()?.len();
        file.seek(SeekFrom::Start(len.saturating_sub(1024)))?;
        let mut tail = Vec::new();
        file.read_to_end(&mut tail)?;
        Ok(&head == b"%PDF-" && tail.windows(5).any(|w| w == b"%%EOF"))
    };
    read().unwrap_or(false)
}

/// Waits until `path` is a whole PDF whose size has stopped changing.
#[cfg(target_os = "macos")]
fn wait_for_pdf(path: &Path) -> Result<(), ShellError> {
    let started = std::time::Instant::now();
    let mut last = 0;
    while started.elapsed() < SAVE_TIMEOUT {
        std::thread::sleep(POLL);
        let len = std::fs::metadata(path).map_or(0, |m| m.len());
        if len > 0 && len == last && is_complete_pdf(path) {
            return Ok(());
        }
        last = len;
    }
    Err(ShellError::Other(
        "the PDF was not finished in time; nothing was saved".into(),
    ))
}

#[cfg(target_os = "macos")]
fn render<R: Runtime>(
    window: &WebviewWindow<R>,
    staged: &Path,
    options: PdfPageOptions,
) -> Result<(), ShellError> {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, ProtocolObject};
    use objc2::{msg_send, sel};
    use objc2_app_kit::{
        NSPaperOrientation, NSPrintInfo, NSPrintJobSavingURL, NSPrintOperation, NSPrintSaveJob,
        NSWindow,
    };
    use objc2_foundation::{NSCopying, NSString, NSURL};

    let target = staged
        .to_str()
        .ok_or_else(|| ShellError::Other("the PDF path is not valid text".into()))?
        .to_owned();
    let (tx, rx) = std::sync::mpsc::channel::<Result<(), &'static str>>();
    window
        .with_webview(move |webview| {
            // SAFETY: Tauri runs this on the main thread and hands over its live WKWebView, which
            // is used only inside this call. The selector is checked before it is sent.
            let started = unsafe {
                let view = &*webview.inner().cast::<AnyObject>();
                let can_print: bool =
                    msg_send![view, respondsToSelector: sel!(printOperationWithPrintInfo:)];
                let host: Option<Retained<NSWindow>> = msg_send![view, window];
                match (can_print, host) {
                    (false, _) => Err("this macOS version cannot save a page as PDF"),
                    (_, None) => Err("the window is closed"),
                    (true, Some(host)) => {
                        // A copy: the shared settings belong to the print panel.
                        let info: Retained<NSPrintInfo> = NSPrintInfo::sharedPrintInfo().copy();
                        info.setJobDisposition(NSPrintSaveJob);
                        // The page's own print CSS supplies the margins, as when it is printed.
                        info.setTopMargin(0.0);
                        info.setRightMargin(0.0);
                        info.setBottomMargin(0.0);
                        info.setLeftMargin(0.0);
                        info.setOrientation(if options.landscape {
                            NSPaperOrientation::Landscape
                        } else {
                            NSPaperOrientation::Portrait
                        });
                        let url = NSURL::fileURLWithPath(&NSString::from_str(&target));
                        let settings = info.dictionary();
                        let key: &ProtocolObject<dyn NSCopying> =
                            ProtocolObject::from_ref(NSPrintJobSavingURL);
                        let () = msg_send![&*settings, setObject: &*url, forKey: key];
                        let operation: Retained<NSPrintOperation> =
                            msg_send![view, printOperationWithPrintInfo: &*info];
                        operation.setShowsPrintPanel(false);
                        operation.setShowsProgressPanel(false);
                        operation.setCanSpawnSeparateThread(true);
                        operation.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
                            &host,
                            None,
                            None,
                            std::ptr::null_mut(),
                        );
                        Ok(())
                    }
                }
            };
            let _ = tx.send(started);
        })
        .map_err(|e| ShellError::Other(format!("webview unavailable: {e}")))?;
    rx.recv_timeout(SAVE_TIMEOUT)
        .map_err(|_| ShellError::Other("the webview did not answer".into()))?
        .map_err(|e| ShellError::Other(e.into()))?;
    wait_for_pdf(staged)
}

#[cfg(windows)]
fn render<R: Runtime>(
    window: &WebviewWindow<R>,
    staged: &Path,
    options: PdfPageOptions,
) -> Result<(), ShellError> {
    use crate::winapi::webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Environment6, ICoreWebView2_2, ICoreWebView2_7,
        COREWEBVIEW2_PRINT_ORIENTATION_LANDSCAPE, COREWEBVIEW2_PRINT_ORIENTATION_PORTRAIT,
    };
    use crate::winapi::webview2_com::PrintToPdfCompletedHandler;
    use crate::winapi::windows::core::{Interface, HSTRING};

    let target = HSTRING::from(staged.as_os_str());
    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    window
        .with_webview(move |webview| {
            let done = tx.clone();
            // SAFETY: Tauri hands over the live controller on its own thread; the COM objects are
            // used only inside this call, and WebView2 keeps the handler alive until it runs.
            let started = unsafe {
                webview.controller().CoreWebView2().and_then(|core| {
                    let environment: ICoreWebView2Environment6 =
                        core.cast::<ICoreWebView2_2>()?.Environment()?.cast()?;
                    let settings = environment.CreatePrintSettings()?;
                    settings.SetOrientation(if options.landscape {
                        COREWEBVIEW2_PRINT_ORIENTATION_LANDSCAPE
                    } else {
                        COREWEBVIEW2_PRINT_ORIENTATION_PORTRAIT
                    })?;
                    settings.SetShouldPrintBackgrounds(true)?;
                    settings.SetShouldPrintHeaderAndFooter(false)?;
                    let handler =
                        PrintToPdfCompletedHandler::create(Box::new(move |result, saved| {
                            let _ = done.send(match result {
                                Err(error) => Err(format!("{error:?}")),
                                Ok(()) if saved => Ok(()),
                                Ok(()) => Err("WebView2 did not write the PDF".to_owned()),
                            });
                            Ok(())
                        }));
                    core.cast::<ICoreWebView2_7>()?
                        .PrintToPdf(&target, &settings, &handler)
                })
            };
            if let Err(error) = started {
                let _ = tx.send(Err(format!("{error:?}")));
            }
        })
        .map_err(|e| ShellError::Other(format!("webview unavailable: {e}")))?;
    rx.recv_timeout(SAVE_TIMEOUT)
        .map_err(|_| ShellError::Other("the PDF was not finished in time".into()))?
        .map_err(|e| ShellError::Other(format!("the PDF could not be written: {e}")))?;
    if is_complete_pdf(staged) {
        Ok(())
    } else {
        Err(ShellError::Other("the written PDF is incomplete".into()))
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn render<R: Runtime>(
    _window: &WebviewWindow<R>,
    _staged: &Path,
    _options: PdfPageOptions,
) -> Result<(), ShellError> {
    Err(ShellError::Unsupported(
        "saving a page as PDF is supported on Windows and macOS only".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_pdf_counts_as_complete() {
        let folder = std::env::temp_dir().join(format!("rk-save-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        let file = folder.join("a.pdf");
        for (bytes, whole) in [
            (&b"%PDF-1.7\nbody\n%%EOF\n"[..], true),
            (&b"%PDF-1.7\nbody"[..], false),
            (&b"body\n%%EOF"[..], false),
            (&b""[..], false),
        ] {
            std::fs::write(&file, bytes).expect("write");
            assert_eq!(is_complete_pdf(&file), whole);
        }
        std::fs::remove_dir_all(&folder).expect("clean up");
    }
}

#[cfg(test)]
mod save_target_grant_tests {
    use super::*;

    #[test]
    fn only_a_granted_pdf_save_target_is_accepted() {
        let folder = tempfile::tempdir().expect("folder");
        let broker = PathBroker::with_app_name("Example");
        let pdf = folder.path().join("a.PDF");
        let other = folder.path().join("a.txt");
        let text = |p: &Path| p.to_string_lossy().into_owned();

        assert!(matches!(
            require_pdf_target(&broker, &text(&pdf)),
            Err(ShellError::BrokerDenied(_))
        ));
        broker.grant_save_target(&pdf).expect("grant");
        broker.grant_save_target(&other).expect("grant");
        assert!(require_pdf_target(&broker, &text(&pdf)).is_ok());
        assert!(matches!(
            require_pdf_target(&broker, &text(&other)),
            Err(ShellError::Invalid(_))
        ));
    }
}
