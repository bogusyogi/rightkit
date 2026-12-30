//! A forwarder that can be cut, which is also an HTTP CONNECT proxy.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

pub struct Forwarder {
    pub address: String,
    down: Arc<AtomicBool>,
    swallow: Arc<AtomicBool>,
    open: Arc<Mutex<Vec<TcpStream>>>,
    /// When each connection was tried.
    pub tries: Arc<Mutex<Vec<Instant>>>,
    /// The first line of each request a proxy read.
    pub asked: Arc<Mutex<Vec<String>>>,
}

impl Forwarder {
    pub fn to(upstream: &str) -> Forwarder {
        Forwarder::start(Some(upstream.to_string()))
    }

    /// Connects where the `CONNECT` line says.
    pub fn proxy() -> Forwarder {
        Forwarder::start(None)
    }

    fn start(upstream: Option<String>) -> Forwarder {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let forwarder = Forwarder {
            address: listener.local_addr().unwrap().to_string(),
            down: Arc::default(),
            swallow: Arc::default(),
            open: Arc::default(),
            tries: Arc::default(),
            asked: Arc::default(),
        };
        let swallow = forwarder.swallow.clone();
        let (down, open, tries, asked) = (
            forwarder.down.clone(),
            forwarder.open.clone(),
            forwarder.tries.clone(),
            forwarder.asked.clone(),
        );
        thread::spawn(move || {
            for client in listener.incoming().flatten() {
                tries.lock().unwrap().push(Instant::now());
                if down.load(Ordering::SeqCst) {
                    continue;
                }
                let (upstream, open, asked) = (upstream.clone(), open.clone(), asked.clone());
                let swallow = swallow.clone();
                thread::spawn(move || relay(client, upstream, open, asked, swallow));
            }
        });
        forwarder
    }

    pub fn cut(&self) {
        self.down.store(true, Ordering::SeqCst);
        for stream in self.open.lock().unwrap().drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    /// From now on what the clients write goes nowhere, and they cannot tell.
    pub fn swallow(&self, on: bool) {
        self.swallow.store(on, Ordering::SeqCst);
    }

    pub fn mend(&self) {
        self.down.store(false, Ordering::SeqCst);
    }
}

fn relay(
    mut client: TcpStream,
    upstream: Option<String>,
    open: Arc<Mutex<Vec<TcpStream>>>,
    asked: Arc<Mutex<Vec<String>>>,
    swallow: Arc<AtomicBool>,
) {
    let target = match upstream {
        Some(target) => target,
        None => {
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") {
                if client.read_exact(&mut byte).is_err() {
                    return;
                }
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            let line = head.lines().next().unwrap_or_default().to_string();
            asked.lock().unwrap().push(line.clone());
            let target = line
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            if client
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .is_err()
            {
                return;
            }
            target
        }
    };
    let Ok(server) = TcpStream::connect(target) else {
        return;
    };
    open.lock()
        .unwrap()
        .extend([client.try_clone().unwrap(), server.try_clone().unwrap()]);
    let (mut from_client, mut to_server) =
        (client.try_clone().unwrap(), server.try_clone().unwrap());
    thread::spawn(move || {
        let mut bytes = [0; 16 * 1024];
        while let Ok(n @ 1..) = from_client.read(&mut bytes) {
            if !swallow.load(Ordering::SeqCst) && to_server.write_all(&bytes[..n]).is_err() {
                break;
            }
        }
        let _ = to_server.shutdown(Shutdown::Both);
    });
    let (mut from_server, mut to_client) = (server, client);
    let _ = std::io::copy(&mut from_server, &mut to_client);
    let _ = to_client.shutdown(Shutdown::Both);
}
