//! Tauri commands for recognizing rendered PDF pages.
//!
//! The page image travels as raw IPC bytes so the frontend does not pay the JSON number-array
//! cost. `rightkit_ocr::page` owns the size limit, the single page slot, the bounded waits, the
//! shared availability probe and the isolated macOS worker protocol.

use std::sync::OnceLock;

use rightkit_ocr::page::PageOcr;
use tauri::State;

use super::DocumentHost;

/// The one page service of the process, built on first use.
#[derive(Default)]
pub struct Ocr(OnceLock<PageOcr>);

impl Ocr {
    fn get(&self, host: &DocumentHost) -> &PageOcr {
        self.0.get_or_init(|| page_ocr(host))
    }
}

/// Vision runs in a fresh child per page; its parent-side lifecycle goes to the diagnostics log.
#[cfg(target_os = "macos")]
fn page_ocr(host: &DocumentHost) -> PageOcr {
    let log = host.log;
    PageOcr::isolated(
        host.ocr_worker_arg,
        Some(std::sync::Arc::new(move |detail: &str| {
            (log.detail)("ocr_worker", rightkit_logs::Level::Info, detail)
        })),
    )
}

#[cfg(not(target_os = "macos"))]
fn page_ocr(_host: &DocumentHost) -> PageOcr {
    PageOcr::in_process()
}

/// Serve one OCR request and answer `true` when this process was started as the worker (`argv[1]`
/// equals `worker_arg`). Call it before any UI or single-instance work.
#[cfg(target_os = "macos")]
pub fn run_ocr_worker_if_requested(worker_arg: &str) -> bool {
    rightkit_ocr::worker::run_if_requested(worker_arg)
}

/// Recognize a rendered PDF page PNG.
#[tauri::command]
pub async fn ocr_page(
    request: tauri::ipc::Request<'_>,
    host: State<'_, DocumentHost>,
    ocr: State<'_, Ocr>,
) -> Result<Vec<rightkit_ocr::OcrLine>, String> {
    match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => ocr.get(&host).recognize(bytes).await,
        tauri::ipc::InvokeBody::Json(_) => {
            Err("OCR page image must be sent as raw IPC bytes, not JSON".to_string())
        }
    }
}

/// Report whether this machine has a usable native OCR backend before the frontend offers OCR.
/// `Err` is transient, so the bridge retries on the next call.
#[tauri::command]
pub async fn ocr_available(
    host: State<'_, DocumentHost>,
    ocr: State<'_, Ocr>,
) -> Result<bool, String> {
    ocr.get(&host).available().await
}
