//! The engine: a program of its own, built by the app's workspace and shipped beside the shell as a sidecar.

use rightapp_protocol::{pong, METHOD_PING};

fn main() {
    let method = std::env::args().nth(1).unwrap_or_default();
    if method == METHOD_PING {
        println!("{}", pong("engine"));
    } else {
        eprintln!("rightapp-engine: unknown method {method:?}");
        std::process::exit(2);
    }
}
