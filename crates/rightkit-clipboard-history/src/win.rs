//! The clipboard's Win32 calls for the history (`clip_capture.rs` reads, `clip_paste.rs`
//! writes): raw declarations (user32, kernel32, shell32), like `send_sys.rs`, so no `windows`
//! crate feature has to change; the registered format names of the spec's 3.1 and 3.5; and
//! small readers and writers over an open clipboard. Each `unsafe` block says what it relies
//! on. Nothing here logs: what is read is item content.

use std::ffi::c_void;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::sync::OnceLock;
use std::time::Duration;

pub type Handle = *mut c_void;

pub const CF_UNICODETEXT: u32 = 13;
pub const CF_DIB: u32 = 8;
pub const CF_HDROP: u32 = 15;
pub const CF_DIBV5: u32 = 17;
const GMEM_MOVEABLE: u32 = 0x0002;

#[allow(non_snake_case)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> Handle;
    fn GlobalFree(memory: Handle) -> Handle;
    fn GlobalLock(memory: Handle) -> *mut c_void;
    fn GlobalUnlock(memory: Handle) -> i32;
    fn GlobalSize(memory: Handle) -> usize;
}

#[allow(non_snake_case)]
#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(owner: Handle) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn GetClipboardData(format: u32) -> Handle;
    fn SetClipboardData(format: u32, memory: Handle) -> Handle;
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
    fn GetClipboardSequenceNumber() -> u32;
    fn EnumClipboardFormats(format: u32) -> u32;
    fn GetClipboardOwner() -> Handle;
    fn AddClipboardFormatListener(window: Handle) -> i32;
    fn RemoveClipboardFormatListener(window: Handle) -> i32;
}

#[allow(non_snake_case)]
#[link(name = "shell32")]
unsafe extern "system" {
    fn DragQueryFileW(drop: Handle, index: u32, buffer: *mut u16, length: u32) -> u32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The registered formats the history reads, tells apart or sets, looked up once.
pub struct Formats {
    pub png: u32,
    pub html: u32,
    pub rtf: u32,
    /// The application's own marker on everything it writes (3.1).
    pub own: u32,
    /// Microsoft's "do not monitor" flag, any value (3.5).
    pub exclude: u32,
    /// Microsoft's history flag: a DWORD, zero means keep out of history (3.5).
    pub no_history: u32,
    pub no_cloud: u32,
}

pub fn formats() -> &'static Formats {
    static FORMATS: OnceLock<Formats> = OnceLock::new();
    // Before a host is installed the own-write name is only the fallback: keep it apart.
    static BEFORE_HOST: OnceLock<Formats> = OnceLock::new();
    let cell = if crate::host::host_installed() {
        &FORMATS
    } else {
        &BEFORE_HOST
    };
    cell.get_or_init(build_formats)
}

fn build_formats() -> Formats {
    let register = |name: &str| {
        let name = wide(name);
        // SAFETY: `name` is NUL-terminated and outlives the call.
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
    };
    Formats {
        png: register("PNG"),
        html: register("HTML Format"),
        rtf: register("Rich Text Format"),
        own: register(&crate::host::own_write_format()),
        exclude: register("ExcludeClipboardContentFromMonitorProcessing"),
        no_history: register("CanIncludeInClipboardHistory"),
        no_cloud: register("CanUploadToCloudClipboard"),
    }
}

/// Whether the clipboard offers `format` (told from its list of formats; nothing is opened).
pub fn available(format: u32) -> bool {
    // SAFETY: only looks at the clipboard's list of formats.
    format != 0 && unsafe { IsClipboardFormatAvailable(format) } != 0
}

/// The clipboard's change count.
pub fn sequence() -> u32 {
    // SAFETY: a plain query.
    unsafe { GetClipboardSequenceNumber() }
}

/// Every format on the clipboard, in the system's order (the clipboard must be open).
pub fn format_list(_open: &Open) -> Vec<u32> {
    let mut list = Vec::new();
    let mut format = 0;
    loop {
        // SAFETY: the clipboard is open (the `Open` borrow); the system walks its own list.
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            return list;
        }
        list.push(format);
    }
}

/// The window that last wrote the clipboard, as a handle value (0 when none).
pub fn owner() -> isize {
    // SAFETY: a plain query.
    unsafe { GetClipboardOwner() as isize }
}

/// Starts or stops the change notification to `window` (a handle value). True when it worked.
pub fn listen(window: isize, on: bool) -> bool {
    // SAFETY: `window` is a window of this thread; a failure only returns zero.
    unsafe {
        if on {
            AddClipboardFormatListener(window as Handle) != 0
        } else {
            RemoveClipboardFormatListener(window as Handle) != 0
        }
    }
}

/// The clipboard held open; closed when dropped.
pub struct Open;

impl Open {
    /// Opens the clipboard, trying again after each of `waits` when another program holds it.
    pub fn acquire(waits: &[u64]) -> Option<Open> {
        let mut delays = vec![0u64];
        delays.extend_from_slice(waits);
        for wait in delays {
            if wait > 0 {
                std::thread::sleep(Duration::from_millis(wait));
            }
            // SAFETY: a null owner associates the open clipboard with the current task.
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return Some(Open);
            }
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: balances the successful OpenClipboard in `acquire`.
        unsafe { CloseClipboard() };
    }
}

// ---- reading (the clipboard must be open) -------------------------------------------------

/// The bytes of `format`, or `None` when it is absent, empty or over `max` bytes.
pub fn read_bytes(_open: &Open, format: u32, max: usize) -> Option<Vec<u8>> {
    if !available(format) {
        return None;
    }
    // SAFETY: the clipboard is open (the `Open` borrow); the handle is only read, within the
    // size the system reports, while locked.
    unsafe {
        let memory = GetClipboardData(format);
        if memory.is_null() {
            return None;
        }
        let size = GlobalSize(memory);
        if size == 0 || size > max {
            return None;
        }
        let pointer = GlobalLock(memory) as *const u8;
        if pointer.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(pointer, size).to_vec();
        GlobalUnlock(memory);
        Some(bytes)
    }
}

/// A DWORD flag format's value.
pub fn read_dword(open: &Open, format: u32) -> Option<u32> {
    let bytes = read_bytes(open, format, 64)?;
    (bytes.len() >= 4).then(|| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// The text (`CF_UNICODETEXT`) up to its NUL, or `None` when it is absent or over `max_bytes`.
pub fn read_text(_open: &Open, max_bytes: usize) -> Option<String> {
    if !available(CF_UNICODETEXT) {
        return None;
    }
    // SAFETY: as `read_bytes`; the UTF-16 units are read within the reported size.
    unsafe {
        let memory = GetClipboardData(CF_UNICODETEXT);
        if memory.is_null() {
            return None;
        }
        let size = GlobalSize(memory);
        if size > max_bytes {
            return None;
        }
        let pointer = GlobalLock(memory) as *const u16;
        if pointer.is_null() {
            return None;
        }
        let units = std::slice::from_raw_parts(pointer, size / 2);
        let end = units
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(units.len());
        let text = String::from_utf16_lossy(&units[..end]);
        GlobalUnlock(memory);
        Some(text)
    }
}

/// The paths of a file copy (`CF_HDROP`), lossy where a name is not valid Unicode.
pub fn read_paths(open: &Open) -> Vec<String> {
    read_path_bufs(open)
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

/// The paths of a file copy (`CF_HDROP`), unchanged.
pub fn read_path_bufs(_open: &Open) -> Vec<std::path::PathBuf> {
    let mut paths = Vec::new();
    if !available(CF_HDROP) {
        return paths;
    }
    // SAFETY: as `read_bytes`; the drop handle is only queried.
    unsafe {
        let drop = GetClipboardData(CF_HDROP);
        if drop.is_null() {
            return paths;
        }
        let count = DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0);
        for index in 0..count {
            let length = DragQueryFileW(drop, index, std::ptr::null_mut(), 0) as usize;
            if length == 0 {
                continue;
            }
            let mut buffer = vec![0u16; length + 1];
            let copied =
                DragQueryFileW(drop, index, buffer.as_mut_ptr(), buffer.len() as u32) as usize;
            if copied > 0 && copied <= length {
                paths.push(std::path::PathBuf::from(std::ffi::OsString::from_wide(
                    &buffer[..copied],
                )));
            }
        }
    }
    paths
}

/// The picture held on the clipboard and its file extension: the registered "PNG" format when
/// an app offers it (`png`), otherwise the DIB as a complete `.bmp` file (`bmp`). `max` bounds
/// the bytes read.
pub fn read_image(open: &Open, max: usize) -> Option<(Vec<u8>, &'static str)> {
    if let Some(png) = read_bytes(open, formats().png, max) {
        return Some((png, "png"));
    }
    let dib = read_bytes(open, CF_DIB, max)?;
    bmp_file(&dib).map(|file| (file, "bmp"))
}

/// A `CF_DIB` block (header, colour table, pixels) as the bytes of a `.bmp` file.
pub fn bmp_file(dib: &[u8]) -> Option<Vec<u8>> {
    let u32_at = |at: usize| {
        dib.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let header = u32_at(0)? as usize;
    if !(40..=dib.len()).contains(&header) {
        return None;
    }
    let bits = dib.get(14..16).map(|b| u16::from_le_bytes([b[0], b[1]]))? as u32;
    let compression = u32_at(16)?;
    let used = u32_at(32)?;
    let colours: usize = if used > 0 {
        used as usize
    } else if bits <= 8 {
        1usize << bits
    } else {
        0
    };
    let masks = if header == 40 {
        match compression {
            3 => 12,
            6 => 16,
            _ => 0,
        }
    } else {
        0
    };
    let offset = 14 + header + masks + colours * 4;
    if offset > 14 + dib.len() {
        return None;
    }
    let total = 14 + dib.len();
    let mut file = Vec::with_capacity(total);
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&(total as u32).to_le_bytes());
    file.extend_from_slice(&[0, 0, 0, 0]);
    file.extend_from_slice(&(offset as u32).to_le_bytes());
    file.extend_from_slice(dib);
    Some(file)
}

/// What the clipboard offers, told from its list of formats alone (nothing is read).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offered {
    Nothing,
    Text,
    /// Files or a picture.
    Other,
}

impl Offered {
    /// Whether what is offered is text; `None` when nothing is offered.
    pub fn is_text(self) -> Option<bool> {
        match self {
            Offered::Nothing => None,
            offered => Some(offered == Offered::Text),
        }
    }
}

pub fn offered() -> Offered {
    if [CF_HDROP, CF_DIB, formats().png].into_iter().any(available) {
        Offered::Other
    } else if available(CF_UNICODETEXT) {
        Offered::Text
    } else {
        Offered::Nothing
    }
}

// ---- writing (the clipboard must be open) -------------------------------------------------

/// Empties the clipboard; what is set after belongs to the window-less open.
pub fn empty(_open: &Open) -> bool {
    // SAFETY: the clipboard is open (the `Open` borrow).
    unsafe { EmptyClipboard() != 0 }
}

/// Sets `format` to `bytes`. The block is handed to the clipboard on success and freed here
/// when it is refused.
pub fn set_bytes(_open: &Open, format: u32, bytes: &[u8]) -> bool {
    if format == 0 {
        return false;
    }
    // SAFETY: the clipboard is open; the block is filled before it is handed over.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1));
        if memory.is_null() {
            return false;
        }
        let pointer = GlobalLock(memory) as *mut u8;
        if pointer.is_null() {
            GlobalFree(memory);
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer, bytes.len());
        GlobalUnlock(memory);
        if SetClipboardData(format, memory).is_null() {
            GlobalFree(memory);
            return false;
        }
    }
    true
}

pub fn set_text(open: &Open, text: &str) -> bool {
    let Some(formats) = rightkit_automation::win::clipboard_text::eager_text_formats(text) else {
        return false;
    };
    let mut complete = true;
    for (format, bytes) in formats {
        complete &= set_bytes(open, format, &bytes);
    }
    complete
}

pub fn set_dword(open: &Open, format: u32, value: u32) -> bool {
    set_bytes(open, format, &value.to_le_bytes())
}

/// A file list as the bytes of `CF_HDROP`: a `DROPFILES` header (the offset of the list, a
/// point, two flags, the last for wide characters) and the paths, each ended by a NUL, the list
/// by another.
pub fn hdrop_bytes<P: AsRef<std::ffi::OsStr>>(paths: &[P]) -> Vec<u8> {
    const HEADER: usize = 20;
    let mut bytes = vec![0u8; HEADER];
    bytes[0..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
    bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
    for path in paths {
        for unit in path.as_ref().encode_wide() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&[0, 0]);
    }
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

/// A file list as `CF_HDROP`.
pub fn set_paths<P: AsRef<std::ffi::OsStr>>(open: &Open, paths: &[P]) -> bool {
    set_bytes(open, CF_HDROP, &hdrop_bytes(paths))
}

/// A movable block of global memory holding `bytes`, for a data object's medium; the receiver
/// frees it. Null when none could be had.
pub fn global_from(bytes: &[u8]) -> Handle {
    // SAFETY: the block is filled before it is handed over.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1));
        if memory.is_null() {
            return memory;
        }
        let pointer = GlobalLock(memory) as *mut u8;
        if pointer.is_null() {
            GlobalFree(memory);
            return std::ptr::null_mut();
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer, bytes.len());
        GlobalUnlock(memory);
        memory
    }
}

/// What a send takes from the clipboard: files first, then an image saved as a file, then text.
pub enum Clip {
    Files(Vec<std::path::PathBuf>),
    Image(std::path::PathBuf),
    Text(String),
    Empty,
}

/// Reads the clipboard for sending. An image is written to `image_dir` as
/// `"{stem} {unix seconds}.{extension}"`; anything over `max` bytes is passed over.
pub fn read_clip(open: &Open, max: usize, image_dir: &std::path::Path, stem: &str) -> Clip {
    let files = read_path_bufs(open);
    if !files.is_empty() {
        return Clip::Files(files);
    }
    if let Some((bytes, extension)) = read_image(open, max)
        && let Some(path) = save_image(image_dir, stem, &bytes, extension)
    {
        return Clip::Image(path);
    }
    match read_text(open, max) {
        Some(text) if !text.is_empty() => Clip::Text(text),
        _ => Clip::Empty,
    }
}

fn save_image(
    folder: &std::path::Path,
    stem: &str,
    bytes: &[u8],
    extension: &str,
) -> Option<std::path::PathBuf> {
    std::fs::create_dir_all(folder).ok()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = folder.join(format!("{stem} {stamp}.{extension}"));
    rightkit_fs::atomic_write(&path, bytes).ok()?;
    Some(path)
}

/// Replaces the clipboard with files. A single PNG of at most `max` bytes is offered as an image
/// too. `on_empty_failed` is called when the old contents could not be cleared.
pub fn replace_with_paths(
    open: &Open,
    paths: &[std::path::PathBuf],
    max: usize,
    on_empty_failed: impl FnOnce(),
) -> bool {
    if !empty(open) {
        on_empty_failed();
    }
    if !set_paths(open, paths) {
        return false;
    }
    let only_png = match paths {
        [only]
            if only
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("png")) =>
        {
            // The size is checked before the file is read.
            std::fs::metadata(only)
                .ok()
                .filter(|meta| meta.len() <= max as u64)
                .and_then(|_| std::fs::read(only).ok())
        }
        _ => None,
    };
    if let Some(png) = only_png.filter(|png| !png.is_empty() && png.len() <= max) {
        set_bytes(open, formats().png, &png);
    }
    true
}

pub fn replace_with_text(open: &Open, text: &str, on_empty_failed: impl FnOnce()) -> bool {
    if !empty(open) {
        on_empty_failed();
    }
    set_text(open, text)
}

/// The clipboard as one host opens it for a single act: how long it waits between tries, the
/// largest payload it takes and where a picture read from it is written.
pub struct OpenRules {
    /// The pauses between tries to open, in milliseconds; one try more than there are pauses.
    pub waits: &'static [u64],
    pub max: usize,
    /// The folder under the temporary directory for [`read_clip`]'s picture.
    pub folder: &'static str,
    pub stem: &'static str,
}

impl OpenRules {
    /// [`read_clip`], or [`Clip::Empty`] when the clipboard cannot be opened.
    pub fn read(&self) -> Clip {
        let folder = std::env::temp_dir().join(self.folder);
        Open::acquire(self.waits).map_or(Clip::Empty, |open| {
            read_clip(&open, self.max, &folder, self.stem)
        })
    }

    pub fn write_files(
        &self,
        paths: &[std::path::PathBuf],
        on_empty_failed: impl FnOnce(),
    ) -> bool {
        Open::acquire(self.waits)
            .is_some_and(|open| replace_with_paths(&open, paths, self.max, on_empty_failed))
    }

    pub fn write_text(&self, text: &str, on_empty_failed: impl FnOnce()) -> bool {
        Open::acquire(self.waits)
            .is_some_and(|open| replace_with_text(&open, text, on_empty_failed))
    }
}

#[cfg(test)]
mod bmp_tests {
    use super::bmp_file;

    fn dib(bits: u16) -> Vec<u8> {
        let mut dib = vec![0u8; 40];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[14..16].copy_from_slice(&bits.to_le_bytes());
        dib
    }

    #[test]
    fn a_dib_gains_a_file_header_that_points_past_its_colour_table() {
        let mut block = dib(8);
        block.extend_from_slice(&[0u8; 256 * 4 + 4]);
        let file = bmp_file(&block).unwrap_or_default();
        assert_eq!(&file[0..2], b"BM");
        assert_eq!(file.len(), 14 + block.len());
        assert_eq!(&file[10..14], &(14u32 + 40 + 1024).to_le_bytes());
    }

    #[test]
    fn a_short_or_truncated_dib_is_refused() {
        assert!(bmp_file(&[0u8; 8]).is_none());
        assert!(bmp_file(&dib(8)).is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::Offered;

    #[test]
    fn an_empty_clipboard_offers_neither_text_nor_anything_else() {
        assert_eq!(Offered::Nothing.is_text(), None);
        assert_eq!(Offered::Text.is_text(), Some(true));
        assert_eq!(Offered::Other.is_text(), Some(false));
    }
}
