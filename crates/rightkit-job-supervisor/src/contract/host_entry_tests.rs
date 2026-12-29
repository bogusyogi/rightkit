use super::*;

struct Closed;
impl Write for Closed {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::BrokenPipe))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_string).collect()
}

#[test]
fn a_result_that_cannot_be_written_exits_3() {
    let d = Dispatcher::new("sample-engine", "1.2.3");
    let run = |out: &mut dyn Write| {
        let mut err = Vec::new();
        run_cli_delivered(
            &d,
            words("ping").into_iter(),
            &mut io::empty(),
            out,
            &mut err,
        )
    };
    let mut out = Vec::new();
    assert_eq!(run(&mut out), 0);
    assert!(!out.is_empty());
    assert_eq!(run(&mut Closed), 3);
}

#[test]
fn version_and_help_are_answered_on_their_streams_and_nothing_else_is() {
    let mut out = Vec::new();
    let mut usage = Vec::new();
    let ask = |text: &str, out: &mut Vec<u8>, usage: &mut Vec<u8>| {
        read_only_reply(&words(text), "1.2.3", "usage: sample", out, usage)
    };
    assert_eq!(ask("--version", &mut out, &mut usage), Some(0));
    assert_eq!(String::from_utf8_lossy(&out), "{\"version\":\"1.2.3\"}\n");
    assert!(usage.is_empty());
    assert_eq!(ask("help", &mut out, &mut usage), Some(0));
    assert_eq!(String::from_utf8_lossy(&usage), "usage: sample\n");
    assert_eq!(ask("doctor --version", &mut out, &mut usage), None);
    assert_eq!(ask("", &mut out, &mut usage), None);
}
