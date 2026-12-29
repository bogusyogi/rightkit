use super::*;

/// Largest launch frame line in bytes, excluding its newline. See [`LaunchFrame`].
pub const MAX_LAUNCH_FRAME_BYTES: usize = 4096;

/// Code of a boot failure caused by the launch frame: the provider failed or panicked, the
/// frame was refused (not one line, or over [`MAX_LAUNCH_FRAME_BYTES`]), or the write failed or
/// did not finish within the hello budget.
pub const LAUNCH_FRAME_FAILED: &str = "launch_frame_failed";

/// The first line a [`SupervisorConfig::with_launch_frame`] engine reads on stdin, before it says
/// hello: `{"type":"launch","schema":..,"version":..,"params":..}`. It carries configuration the
/// engine needs before it starts slow work (for example which model backend to load).
///
/// The line is held in zeroizing bytes, is never parsed again by the supervisor, and appears in
/// no log, error, exit reason, stderr tail or lifecycle event. The type has no `Clone`, and its
/// `Debug` shows the length only.
///
/// The frame must be one line (no `\n` or `\r`) of at most [`MAX_LAUNCH_FRAME_BYTES`] bytes; the
/// supervisor refuses anything else before it spawns the engine.
pub struct LaunchFrame {
    pub(super) line: Zeroizing<Vec<u8>>,
}

impl fmt::Debug for LaunchFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LaunchFrame({} bytes)", self.line.len())
    }
}

/// A writer that refuses to grow past a fixed capacity, so serialising a frame never reallocates
/// (a reallocation would leave an unzeroed copy of the payload behind).
pub(super) struct CappedWriter<'a> {
    pub(super) buf: &'a mut Vec<u8>,
    pub(super) cap: usize,
}

impl io::Write for CappedWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.buf.len() + data.len() > self.cap {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "launch frame too large",
            ));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl LaunchFrame {
    /// Serialise `{"type":"launch","schema":schema,"version":version,"params":params}`. Fails
    /// with `bad_input` when the line would pass [`MAX_LAUNCH_FRAME_BYTES`] or `params` does not
    /// serialise; the message never contains the params.
    pub fn new(schema: &str, version: u32, params: &impl Serialize) -> JobResult<Self> {
        #[derive(Serialize)]
        struct Wire<'a, P: Serialize> {
            #[serde(rename = "type")]
            kind: &'static str,
            schema: &'a str,
            version: u32,
            params: &'a P,
        }
        let mut line = Zeroizing::new(Vec::with_capacity(MAX_LAUNCH_FRAME_BYTES));
        let wire = Wire {
            kind: "launch",
            schema,
            version,
            params,
        };
        let cap = MAX_LAUNCH_FRAME_BYTES;
        let written = serde_json::to_writer(
            CappedWriter {
                buf: &mut line,
                cap,
            },
            &wire,
        );
        match written {
            Ok(()) => Ok(Self { line }),
            Err(e) if e.is_io() => Err(JobError::bad_input(format!(
                "launch frame exceeds {MAX_LAUNCH_FRAME_BYTES} bytes"
            ))),
            Err(_) => Err(JobError::bad_input("launch frame params did not serialize")),
        }
    }

    /// A frame from an already serialised line (no trailing newline). Not checked here: the
    /// supervisor refuses a line with `\n` or `\r` in it, an empty line, or one over
    /// [`MAX_LAUNCH_FRAME_BYTES`] before it spawns the engine, failing the boot with
    /// `launch_frame_failed`.
    pub fn from_json_line(line: Zeroizing<Vec<u8>>) -> Self {
        Self { line }
    }

    /// Length of the line in bytes, without its newline.
    pub fn len(&self) -> usize {
        self.line.len()
    }

    /// Whether the line is empty (always refused at boot).
    pub fn is_empty(&self) -> bool {
        self.line.is_empty()
    }

    pub(super) fn check(&self) -> Result<(), &'static str> {
        if self.line.is_empty() {
            Err("launch frame is empty")
        } else if self.line.len() > MAX_LAUNCH_FRAME_BYTES {
            Err("launch frame is over the size limit")
        } else if self.line.iter().any(|b| *b == b'\n' || *b == b'\r') {
            Err("launch frame is not one line")
        } else {
            Ok(())
        }
    }
}

/// Write `frame` and a newline to `writer` on its own thread and hand the writer back, so the
/// caller can pass it on. Returns an error if the write fails or has not finished within
/// `timeout`: a child that never reads stdin must not hang the boot (an OS pipe holds only so
/// much, and Windows' anonymous pipes buffer as little as 4 KiB). On a timeout the writer stays
/// with the blocked thread, which ends once the child is killed and the pipe breaks; the frame is
/// dropped (zeroized) when that thread finishes.
pub(super) fn deliver_launch_frame<W: io::Write + Send + 'static>(
    mut writer: W,
    frame: LaunchFrame,
    timeout: Duration,
) -> Result<W, &'static str> {
    let (tx, rx) = channel::<io::Result<W>>();
    let spawned = thread::Builder::new()
        .name("launch-frame".into())
        .spawn(move || {
            let result = writer
                .write_all(&frame.line)
                .and_then(|()| writer.write_all(b"\n"))
                .and_then(|()| writer.flush())
                .map(|()| writer);
            drop(frame);
            let _ = tx.send(result);
        });
    if spawned.is_err() {
        return Err("launch frame writer thread did not start");
    }
    match rx.recv_timeout(timeout) {
        Ok(Ok(w)) => Ok(w),
        Ok(Err(_)) => Err("launch frame write failed"),
        Err(RecvTimeoutError::Timeout) => Err("launch frame write timed out"),
        Err(RecvTimeoutError::Disconnected) => Err("launch frame writer ended abnormally"),
    }
}

/// Serializer for the params of a raw call ([`EngineSupervisor::call_raw_with`],
/// [`HandshakeCall::new`]): JSON into a zeroizing buffer, capped, without a `serde_json::Value`
/// copy of the data.
pub struct RawParams;

impl RawParams {
    /// Serialize `value` as one compact line of JSON into a buffer allocated at its final size
    /// (so no reallocation leaves an unzeroed copy behind), wiped when it is dropped. `value` is
    /// walked twice, first to count the bytes. Fails with `bad_input` when the JSON would exceed
    /// `cap` bytes or `value` does not serialize; the message never contains the data.
    pub fn serialize(value: &impl Serialize, cap: usize) -> JobResult<Zeroizing<Vec<u8>>> {
        struct Count {
            len: usize,
            cap: usize,
        }
        impl io::Write for Count {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                if self.len + data.len() > self.cap {
                    return Err(io::Error::new(io::ErrorKind::WriteZero, "over the cap"));
                }
                self.len += data.len();
                Ok(data.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let refuse = |e: serde_json::Error| {
            if e.is_io() {
                JobError::bad_input(format!("params exceed {cap} bytes"))
            } else {
                JobError::bad_input("params did not serialize")
            }
        };
        let mut count = Count { len: 0, cap };
        serde_json::to_writer(&mut count, value).map_err(refuse)?;
        let mut buf = Zeroizing::new(Vec::with_capacity(count.len));
        serde_json::to_writer(
            CappedWriter {
                buf: &mut buf,
                cap: count.len,
            },
            value,
        )
        .map_err(refuse)?;
        Ok(buf)
    }
}

/// How a failed [`HandshakeCall`] is treated. See [`SupervisorConfig::with_handshake`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandshakeMode {
    /// Any failure of the call (an engine error reply, a transport failure, a timeout) fails the
    /// boot, exactly like a failed snapshot replay.
    Required,
    /// An engine *error reply* (`ok: false`) is tolerated: the boot continues and a fixed,
    /// non-secret code is reported on the lifecycle stream (never the params, never the engine's
    /// message). Any *transport* failure still fails the boot, whatever the mode: a write error,
    /// `DELIVERY_UNKNOWN`, a timeout, the engine exiting or closing the connection, a protocol
    /// error, a frame over the limit, or a call the supervisor refused locally (`bad_input`).
    /// A connection that died is never reported `Ready`.
    BestEffort,
}

/// One call of a per-generation handshake: a method and its `params`, already serialized as a
/// single line of JSON, and what a failure means. Built by the provider given to
/// [`SupervisorConfig::with_handshake`], consumed by the supervisor, never kept.
///
/// `params_json` is JSON text, not a value: the supervisor never parses it into a
/// `serde_json::Value`, so the only copies of a secret in it are the caller's `Zeroizing` buffer
/// and the outbound frame buffer (see [`EngineClient::call_timeout_raw`]).
///
/// The type has no `Clone`, and its `Debug` shows the method and the params' length only.
#[non_exhaustive]
pub struct HandshakeCall {
    pub(super) method: String,
    pub(super) params_json: Zeroizing<Vec<u8>>,
    pub(super) mode: HandshakeMode,
}

impl HandshakeCall {
    /// `params_json` must be exactly one JSON value on one line (no `\n` or `\r` anywhere);
    /// anything else is refused with `bad_input` before a byte is written, and fails the boot
    /// whatever `mode` says.
    pub fn new(
        method: impl Into<String>,
        params_json: Zeroizing<Vec<u8>>,
        mode: HandshakeMode,
    ) -> Self {
        Self {
            method: method.into(),
            params_json,
            mode,
        }
    }
    /// The engine method this call invokes.
    pub fn method(&self) -> &str {
        &self.method
    }
    /// How a failure of this call is treated.
    pub fn mode(&self) -> HandshakeMode {
        self.mode
    }
}

impl fmt::Debug for HandshakeCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandshakeCall")
            .field("method", &self.method)
            .field("params_len", &self.params_json.len())
            .field("mode", &self.mode)
            .finish()
    }
}
