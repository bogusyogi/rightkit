#![cfg(unix)]

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use rightkit_daemon::{Suite, endpoint_for, open_stream};
use rightkit_pty_keeper::{allow, serve, wire};

fn until(reader: &mut dyn Read, marker: &str) -> String {
    let started = Instant::now();
    let mut seen = Vec::new();
    let mut chunk = [0u8; 512];
    while !String::from_utf8_lossy(&seen).contains(marker) {
        assert!(started.elapsed() < Duration::from_secs(5), "no {marker}");
        let n = reader.read(&mut chunk).unwrap();
        assert!(n > 0, "closed before {marker}");
        seen.extend_from_slice(&chunk[..n]);
    }
    String::from_utf8_lossy(&seen).into_owned()
}

#[test]
fn a_lost_client_resumes_the_same_shell() {
    let dir = std::env::temp_dir().join(format!("rk-keep-{}", std::process::id()));
    let server = serve(&dir, vec!["/bin/sh".into()]).unwrap();
    let endpoint = endpoint_for(&Suite::at(&dir).unwrap(), "terminal");
    let open = |request: &str| {
        let mut stream = open_stream(&endpoint).unwrap();
        writeln!(stream.writer, "{request}").unwrap();
        stream
    };
    until(
        &mut open("new a 80 24").reader,
        "no the terminal is not allowed",
    );
    allow(&dir, true).unwrap();
    until(&mut open("resume a 80 24").reader, "no no such session");

    let mut first = open("new a 80 24");
    first
        .writer
        .write_all(&wire::input_frames(b"X=kept; echo pid-$$-\"done\"\n"))
        .unwrap();
    let before = until(&mut first.reader, "-done\r\n");
    drop(first);

    let mut second = open("resume a 80 24");
    second
        .writer
        .write_all(&wire::input_frames(b"echo $X-$$-\"end\"\n"))
        .unwrap();
    let after = until(&mut second.reader, "-end\r\n");
    let pid = after
        .split("kept-")
        .nth(1)
        .unwrap()
        .split("-end")
        .next()
        .unwrap();
    assert!(before.contains(&format!("pid-{pid}-done")));

    until(&mut open("close a").reader, "ok");
    until(&mut open("resume a 80 24").reader, "no no such session");
    // The socket file goes first: quitting must still end.
    std::fs::remove_dir_all(&dir).unwrap();
    let quitting = Instant::now();
    drop(server);
    assert!(quitting.elapsed() < Duration::from_secs(5));
}
