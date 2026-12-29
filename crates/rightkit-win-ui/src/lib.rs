//! Win32 UI toolkit: RAII wrappers for windows and GDI objects (`raii`), a software canvas
//! (`canvas`), a GDI surface and text painter (`surface`, `text_layout`), vector marks
//! (`glyphs`) and shell file icons (`fileicon`). Everything is Windows-only; on other systems
//! the crate is empty.

#[cfg(windows)]
pub mod accent;
#[cfg(windows)]
pub mod canvas;
#[cfg(any(windows, test))]
pub mod clock;
#[cfg(windows)]
pub mod diag;
#[cfg(windows)]
pub mod dropped;
#[cfg(windows)]
pub mod event;
#[cfg(windows)]
pub mod fileicon;
#[cfg(windows)]
pub mod glyphs;
#[cfg(windows)]
pub mod locale;
#[cfg(windows)]
pub mod menu;
#[cfg(windows)]
pub mod process;
#[cfg(windows)]
pub mod question;
#[cfg(windows)]
pub mod raii;
#[cfg(windows)]
pub mod screen;
#[cfg(windows)]
pub mod session;
#[cfg(windows)]
pub mod surface;
#[cfg(windows)]
pub mod text_layout;
#[cfg(windows)]
pub mod thumbnails;
#[cfg(windows)]
pub mod timer;

#[cfg(all(windows, feature = "wic"))]
pub mod wic;
