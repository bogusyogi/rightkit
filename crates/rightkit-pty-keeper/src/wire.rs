//! What a client sends. A request is one line; after `ok` to `new` or `resume`, the client sends
//! frames (kind, big-endian `u16` length, bytes) and receives raw terminal bytes.

/// The most one input frame carries.
pub const MAX_FRAME: usize = 8 * 1024;
pub(crate) const INPUT: u8 = 0;
pub(crate) const RESIZE: u8 = 1;

/// Keystrokes as frames.
pub fn input_frames(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in bytes.chunks(MAX_FRAME) {
        out.push(INPUT);
        out.extend_from_slice(&(chunk.len() as u16).to_be_bytes());
        out.extend_from_slice(chunk);
    }
    out
}

/// A new size in cells as a frame.
pub fn resize_frame(cols: u16, rows: u16) -> [u8; 7] {
    let (c, r) = (cols.to_be_bytes(), rows.to_be_bytes());
    [RESIZE, 0, 4, c[0], c[1], r[0], r[1]]
}
