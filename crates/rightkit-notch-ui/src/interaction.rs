//! What the pointer is doing on the docked windows.

use crate::layout::{Edge, Handle};
use crate::panels::Bounds;
use crate::render;
use windows::Win32::Foundation::POINT;

pub struct Drag {
    pub panel: isize,
    pub id: String,
    pub grab: i32,
    pub edge: Edge,
    pub folded: bool,
    pub dpi: u32,
    pub monitor: Bounds,
    pub left: i32,
    pub top: i32,
    pub moved: bool,
}

pub struct Preview {
    pub alongs: Vec<(String, u16)>,
}

/// The hover, the presses and a drag.
pub struct Interaction {
    pub hover: Option<(isize, usize)>,
    pub tracking: Option<isize>,
    pub press: Option<(isize, usize)>,
    pub handle: Option<(isize, Handle)>,
    pub press_orb: Option<isize>,
    pub press_from: Option<POINT>,
    pub mini: Option<(isize, Handle)>,
    pub band: bool,
    pub press_mini: Option<isize>,
    pub preview: Option<Preview>,
    pub press_body: Option<isize>,
    pub pressed: Option<(isize, render::Press)>,
    pub drag: Option<Drag>,
}

impl Interaction {
    pub const fn new() -> Self {
        Self {
            hover: None,
            tracking: None,
            press: None,
            handle: None,
            press_orb: None,
            press_from: None,
            mini: None,
            band: false,
            press_mini: None,
            preview: None,
            press_body: None,
            pressed: None,
            drag: None,
        }
    }
}

impl Default for Interaction {
    fn default() -> Self {
        Self::new()
    }
}
