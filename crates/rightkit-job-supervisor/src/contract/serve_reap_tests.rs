//! `serve_report` admits and answers later frames while a long request is still running.

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);
impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Buf {
    fn responses(&self) -> Vec<Value> {
        let bytes = self.0.lock().unwrap().clone();
        String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|v| v["type"] == "response")
            .collect()
    }
    fn response_count(&self) -> usize {
        self.responses().len()
    }
    fn answered(&self, id: u64) -> bool {
        self.responses().iter().any(|v| v["id"] == id)
    }
}

/// `fast`, `block` and `boom` are long; `quick` is answered inline. `block` waits for
/// `release`; `boom` panics.
struct Cmds {
    release: Arc<AtomicBool>,
}
impl CommandSet for Cmds {
    fn methods(&self) -> Vec<String> {
        ["fast", "block", "boom", "quick"]
            .map(String::from)
            .to_vec()
    }
    fn is_long(&self, method: &str, _: &Value) -> bool {
        method != "quick"
    }
    fn call(&self, method: &str, _: &Value, _: bool, _: &Sink) -> JobResult<Value> {
        match method {
            "block" => {
                let until = Instant::now() + Duration::from_secs(10);
                while !self.release.load(Ordering::SeqCst) {
                    if Instant::now() >= until {
                        return Err(JobError::new("timeout", "block was never released"));
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(json!({"released": true}))
            }
            "boom" => panic!("handler exploded"),
            _ => Ok(json!({})),
        }
    }
}

#[test]
fn a_framed_run_writes_one_bounded_line_and_answers_the_contracts_exit_code() {
    struct Locked;
    impl CommandSet for Locked {
        fn methods(&self) -> Vec<String> {
            vec!["open".into()]
        }
        fn call(&self, _: &str, _: &Value, _: bool, _: &Sink) -> JobResult<Value> {
            Err(JobError::new("locked", "not yet"))
        }
    }
    let run = |args: &[&str], limit: usize| {
        let (d, _release) = dispatcher();
        let d = d.with(Arc::new(Locked));
        let mut out = Vec::new();
        let code = run_cli_framed(
            &d,
            args.iter().map(|a| a.to_string()),
            &mut io::empty(),
            &mut out,
            &mut io::sink(),
            &Framing {
                limit,
                refusal_codes: &["locked"],
                unknown_codes: &["unreachable"],
            },
        );
        (code.ok(), String::from_utf8(out).unwrap())
    };

    let (code, printed) = run(&["quick"], 64);
    assert_eq!((code, printed.as_str()), (Some(0), "{}\n"));

    // The runner answers 1 for a refusal; the contract's code list makes it 2.
    let (code, printed) = run(&["open"], 1024);
    assert_eq!((code, printed.lines().count()), (Some(2), 1));

    let (code, printed) = run(&["--help"], 4);
    assert_eq!(code, Some(0));
    assert!(printed.lines().count() > 1);

    assert_eq!(run(&["open"], 4), (None, String::new()));
}

fn dispatcher() -> (Dispatcher, Arc<AtomicBool>) {
    let release = Arc::new(AtomicBool::new(false));
    let d = Dispatcher::new("t", "1").with(Arc::new(Cmds {
        release: Arc::clone(&release),
    }));
    (d, release)
}

/// A reader whose next line comes from a closure run on the serving thread each time the
/// loop needs input, so the closure can wait for answers, and end the stream (`None`).
struct FnReader {
    next: Box<dyn FnMut() -> Option<String>>,
    buf: Vec<u8>,
    pos: usize,
    eof: bool,
}
impl FnReader {
    fn new(next: impl FnMut() -> Option<String> + 'static) -> Self {
        Self {
            next: Box::new(next),
            buf: Vec::new(),
            pos: 0,
            eof: false,
        }
    }
}
impl Read for FnReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let chunk = self.fill_buf()?;
        let n = chunk.len().min(out.len());
        out[..n].copy_from_slice(&chunk[..n]);
        self.consume(n);
        Ok(n)
    }
}
impl BufRead for FnReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.pos >= self.buf.len() && !self.eof {
            match (self.next)() {
                Some(mut line) => {
                    line.push('\n');
                    self.buf = line.into_bytes();
                }
                None => {
                    self.eof = true;
                    self.buf.clear();
                }
            }
            self.pos = 0;
        }
        Ok(&self.buf[self.pos..])
    }
    fn consume(&mut self, n: usize) {
        self.pos += n;
    }
}

fn req(id: u64, method: &str) -> String {
    json!({"type": "request", "id": id, "method": method}).to_string()
}

fn wait_until(what: &str, cond: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while !cond() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn an_unfinished_request_does_not_block_admission_of_later_frames() {
    const FAST: u64 = 20;
    let (d, release) = dispatcher();
    let out = Buf::default();
    let probe = out.clone();
    let blocked_unanswered = Arc::new(AtomicBool::new(false));
    let unanswered_w = Arc::clone(&blocked_unanswered);
    let release_w = Arc::clone(&release);
    let mut step = 0u64;
    let reader = FnReader::new(move || {
        step += 1;
        match step {
            1 => Some(req(1, "block")),
            // Later frames are admitted and answered while id 1 is still running.
            s if s <= FAST + 1 => {
                wait_until("fast answers", || probe.response_count() as u64 >= s - 2);
                Some(req(s, "fast"))
            }
            s if s == FAST + 2 => {
                wait_until("last fast answer", || probe.response_count() as u64 >= FAST);
                unanswered_w.store(!probe.answered(1), Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(150));
                Some(req(200, "quick"))
            }
            s if s == FAST + 3 => Some(req(201, "quick")),
            _ => {
                release_w.store(true, Ordering::SeqCst);
                None
            }
        }
    });
    let report = serve_report(Arc::new(d), reader, out.clone(), false).unwrap();
    assert_eq!(report, ServeReport { detached: 0 });
    assert!(blocked_unanswered.load(Ordering::SeqCst));
    assert!(out.answered(200) && out.answered(201));
    // Default drain: serve joined the released request and its answer is there.
    let r1 = out.responses().into_iter().find(|v| v["id"] == 1).unwrap();
    assert_eq!(r1["ok"], true);
    assert_eq!(out.response_count() as u64, FAST + 3);
}
