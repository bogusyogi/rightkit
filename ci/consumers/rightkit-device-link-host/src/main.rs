use rightkit_device_link_host::{HostError, LiveMesh, METHODS, TOPICS};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    let live = LiveMesh::new();
    check("no mesh runs before the host starts", live.mesh().is_none());
    check(
        "no identity is open before the host starts",
        live.own_id().is_none(),
    );
    let refused = HostError::retry("mesh_off", "the device link is not running");
    check(
        "an error keeps its code and may be tried again",
        refused.code == "mesh_off" && refused.retryable,
    );
    check(
        "the host serves pairing and removal",
        METHODS.contains(&"device.pair.start") && METHODS.contains(&"device.revoke"),
    );
    check(
        "the host announces a removed device",
        TOPICS.contains(&"device.revoked"),
    );
}
