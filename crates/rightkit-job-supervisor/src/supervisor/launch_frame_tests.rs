use super::*;
use std::sync::mpsc::sync_channel;

fn frame(bytes: &[u8]) -> LaunchFrame {
    LaunchFrame::from_json_line(Zeroizing::new(bytes.to_vec()))
}

/// Shares its buffer so a test can read what the writer thread wrote.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);
impl io::Write for Shared {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A pipe nobody reads: every write blocks until the test releases it.
struct Stuck(std::sync::mpsc::Receiver<()>);
impl io::Write for Stuck {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        let _ = self.0.recv();
        Err(io::Error::from(io::ErrorKind::BrokenPipe))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Broken;
impl io::Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::BrokenPipe))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn writes_the_line_then_a_newline_and_returns_the_writer() {
    let out = Shared::default();
    let back = deliver_launch_frame(out.clone(), frame(b"{\"a\":1}"), Duration::from_secs(5));
    assert!(back.is_ok());
    assert_eq!(*out.0.lock().unwrap(), b"{\"a\":1}\n");
}

#[test]
fn a_reader_that_never_drains_ends_at_the_timeout_not_forever() {
    // A frame at the size limit, as on a Windows pipe whose buffer is only 4 KiB.
    let (release, stuck) = sync_channel::<()>(1);
    let began = Instant::now();
    let r = deliver_launch_frame(
        Stuck(stuck),
        frame(&vec![b'x'; MAX_LAUNCH_FRAME_BYTES]),
        Duration::from_millis(150),
    );
    assert_eq!(r.err(), Some("launch frame write timed out"));
    assert!(began.elapsed() < Duration::from_secs(3));
    // Killing the child breaks the pipe; the writer thread then ends on its own.
    release.send(()).unwrap();
}

#[test]
fn a_broken_pipe_is_a_write_failure() {
    let r = deliver_launch_frame(Broken, frame(b"{}"), Duration::from_secs(5));
    assert_eq!(r.err(), Some("launch frame write failed"));
}

#[test]
fn check_accepts_exactly_one_nonempty_line_within_the_limit() {
    assert!(frame(b"{}").check().is_ok());
    assert!(frame(&vec![b'x'; MAX_LAUNCH_FRAME_BYTES]).check().is_ok());
    assert!(frame(&vec![b'x'; MAX_LAUNCH_FRAME_BYTES + 1])
        .check()
        .is_err());
    assert!(frame(b"").check().is_err());
    assert!(frame(b"a\nb").check().is_err());
    assert!(frame(b"a\r").check().is_err());
    assert!(!format!("{:?}", frame(b"SECRET")).contains("SECRET"));
}
