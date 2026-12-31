//! The byte pump of a tunnel between real loopback sockets: when the far side is cut off, this computer's
//! program sees its connection end at once.
use std::io::{self, Read};
use std::net::{Ipv4Addr, TcpListener};
use std::time::{Duration, Instant};

use rightkit_device_link_protocol::host_support::pump_socket;
use rightkit_device_link_protocol::tunnel::connect_local;

/// A mesh stream that brings one byte and is cut off `after` later.
struct CutOff {
    brought: bool,
    after: Duration,
}

impl Read for CutOff {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !std::mem::replace(&mut self.brought, true) {
            buf[0] = b'x';
            return Ok(1);
        }
        std::thread::sleep(self.after);
        Err(io::ErrorKind::ConnectionAborted.into())
    }
}

fn ends_within(after: Duration) -> Duration {
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a local server");
    let port = server.local_addr().expect("its address").port();
    let tcp = connect_local(port, Duration::from_secs(5)).expect("connects");
    tcp.set_nodelay(true).expect("no delay");
    let (mut served, _) = server.accept().expect("accepts");
    served
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("a timeout");
    let cut_off = CutOff {
        brought: false,
        after,
    };
    let pump =
        std::thread::spawn(move || pump_socket(tcp, cut_off, io::sink(), 1024, "test-pump-up"));
    let mut byte = [0u8; 1];
    served.read_exact(&mut byte).expect("the byte arrives");
    let started = Instant::now();
    match served.read(&mut byte) {
        Ok(0) => {}
        Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
        other => panic!("cut off after {after:?}, the program's end is still open: {other:?}"),
    }
    let took = started.elapsed();
    drop(served);
    assert!(pump.join().expect("the pump").is_some());
    took
}

#[test]
fn a_cut_off_tunnel_ends_the_programs_connection_while_it_waits_for_bytes() {
    // By then the pump's other thread waits in a read of the socket.
    assert!(ends_within(Duration::from_millis(300)) < Duration::from_secs(2));
}

#[test]
fn a_tunnel_cut_off_at_once_ends_the_programs_connection() {
    for _ in 0..20 {
        assert!(ends_within(Duration::ZERO) < Duration::from_secs(2));
    }
}
