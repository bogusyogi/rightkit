//! The Windows file dialog that answers a picked shortcut itself (#414). The dialog plugin always
//! follows a `.lnk` to its target and has no option against it.

use crate::commands::PickOptions;
use crate::error::ShellError;
use crate::winapi::windows::core::{Error, HSTRING, PCWSTR};
use crate::winapi::windows::Win32::Foundation::ERROR_CANCELLED;
use crate::winapi::windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use crate::winapi::windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use crate::winapi::windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, FOS_FORCEFILESYSTEM,
    FOS_NODEREFERENCELINKS, SIGDN_FILESYSPATH,
};
use std::path::PathBuf;

fn failed(error: Error) -> ShellError {
    ShellError::Other(format!("file dialog: {error}"))
}

/// Runs on its own thread so the apartment it needs never depends on how the caller's was set up.
pub(crate) fn pick_file(options: &PickOptions) -> Result<Option<PathBuf>, ShellError> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| -> Result<Option<PathBuf>, ShellError> {
                // SAFETY: the first COM call on a new thread; balanced by `CoUninitialize` below.
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
                    .ok()
                    .map_err(failed)?;
                let picked = show(options);
                // SAFETY: every COM object `show` made was dropped when it returned.
                unsafe { CoUninitialize() };
                picked
            })
            .join()
            .unwrap_or_else(|_| Err(ShellError::Other("file dialog: its thread stopped".into())))
    })
}

fn show(options: &PickOptions) -> Result<Option<PathBuf>, ShellError> {
    let filters: Vec<(HSTRING, HSTRING)> = options
        .filters
        .iter()
        .flatten()
        .map(|(name, extensions)| {
            let patterns: Vec<String> = extensions.iter().map(|e| format!("*.{e}")).collect();
            (
                HSTRING::from(name.as_str()),
                HSTRING::from(patterns.join(";")),
            )
        })
        .collect();
    let specs: Vec<COMDLG_FILTERSPEC> = filters
        .iter()
        .map(|(name, pattern)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(name.as_ptr()),
            pszSpec: PCWSTR(pattern.as_ptr()),
        })
        .collect();
    // SAFETY: COM is initialised on this thread. `filters` outlives the dialog, so every string
    // `specs` points at stays valid, and the returned path is read before it is freed once.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).map_err(failed)?;
        let flags = dialog.GetOptions().map_err(failed)?;
        dialog
            .SetOptions(flags | FOS_FORCEFILESYSTEM | FOS_NODEREFERENCELINKS)
            .map_err(failed)?;
        if let Some(title) = options.title.as_deref().filter(|t| !t.trim().is_empty()) {
            dialog.SetTitle(&HSTRING::from(title)).map_err(failed)?;
        }
        if !specs.is_empty() {
            dialog.SetFileTypes(&specs).map_err(failed)?;
        }
        if let Some(dir) = options
            .directory
            .as_deref()
            .filter(|d| !d.trim().is_empty())
        {
            // A hint only: a folder that cannot be opened leaves the dialog where it starts.
            match SHCreateItemFromParsingName::<_, _, IShellItem>(
                &HSTRING::from(dir),
                None::<&IBindCtx>,
            ) {
                Ok(item) => dialog.SetFolder(&item).map_err(failed)?,
                Err(error) => eprintln!("rightkit-tauri-shell: start folder ignored: {error}"),
            }
        }
        if let Err(error) = dialog.Show(None) {
            if error.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(None);
            }
            return Err(failed(error));
        }
        let item = dialog.GetResult().map_err(failed)?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(failed)?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast_const().cast()));
        path.map(|p| Some(PathBuf::from(p)))
            .map_err(|e| ShellError::Io(format!("picked path: {e}")))
    }
}
