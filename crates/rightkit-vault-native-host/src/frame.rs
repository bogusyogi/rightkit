//! The browser native-messaging frame: a 4-byte length in the machine's native byte order, then that many bytes of
//! UTF-8 JSON. Chromium and Firefox both use it on stdin and stdout.
use std::fmt;
use std::io::{self, Read, Write};

/// The largest request the host reads. A login request is a few hundred bytes; the browser's own limit is 64 MiB.
pub const MAX_INBOUND_BYTES: usize = 64 * 1024;

/// The largest reply the host writes. The browsers refuse more than 1 MiB from a host.
pub const MAX_OUTBOUND_BYTES: usize = 256 * 1024;

/// Why a frame could not be read or written. After any error but [`FrameError::Closed`] the stream is not trusted
/// to be on a frame boundary: the caller ends the process.
#[derive(Debug)]
pub enum FrameError {
    /// The peer closed the stream between frames. Normal shutdown.
    Closed,
    /// The stream ended inside a header or a body.
    Truncated,
    /// A zero-length frame.
    Empty,
    /// The declared length is over the limit. The body was not read.
    TooLarge(usize),
    Io(io::Error),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::Closed => f.write_str("the browser closed the connection"),
            FrameError::Truncated => f.write_str("a frame was cut short"),
            FrameError::Empty => f.write_str("an empty frame"),
            FrameError::TooLarge(_) => f.write_str("a frame is over the size limit"),
            FrameError::Io(_) => f.write_str("the stream failed"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Read one frame of at most `max` bytes. The declared length is checked before any body byte is read or any buffer is
/// allocated, so a hostile header costs four bytes.
pub fn read_frame<R: Read>(reader: &mut R, max: usize) -> Result<Vec<u8>, FrameError> {
    let mut header = [0u8; 4];
    let mut got = 0usize;
    while got < header.len() {
        let Some(rest) = header.get_mut(got..) else {
            return Err(FrameError::Truncated);
        };
        match reader.read(rest) {
            Ok(0) => {
                return Err(if got == 0 {
                    FrameError::Closed
                } else {
                    FrameError::Truncated
                })
            }
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(FrameError::Io(e)),
        }
    }
    let declared = usize::try_from(u32::from_ne_bytes(header)).unwrap_or(usize::MAX);
    if declared == 0 {
        return Err(FrameError::Empty);
    }
    if declared > max {
        return Err(FrameError::TooLarge(declared));
    }
    let mut body = vec![0u8; declared];
    reader.read_exact(&mut body).map_err(|e| {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            FrameError::Truncated
        } else {
            FrameError::Io(e)
        }
    })?;
    Ok(body)
}

/// Write one frame and flush. A body over `max` or empty is refused before anything is written.
pub fn write_frame<W: Write>(writer: &mut W, body: &[u8], max: usize) -> Result<(), FrameError> {
    if body.is_empty() {
        return Err(FrameError::Empty);
    }
    if body.len() > max {
        return Err(FrameError::TooLarge(body.len()));
    }
    let len = u32::try_from(body.len()).map_err(|_| FrameError::TooLarge(body.len()))?;
    writer
        .write_all(&len.to_ne_bytes())
        .and_then(|()| writer.write_all(body))
        .and_then(|()| writer.flush())
        .map_err(FrameError::Io)
}
