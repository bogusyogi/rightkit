use rightkit_elevated_service::{run, ServiceConfig};

const CONFIG: ServiceConfig = ServiceConfig {
    app_name: "Consumer",
    service_name: "RightKitConsumerElevated",
    display_name: "RightKit consumer elevated runner",
    description: "Registry consumer configuration",
    pipe_name: r"\\.\pipe\rightkit-consumer-elevated",
    exe_name: "consumer-elevated.exe",
    folder: &["RightKitConsumer"],
    request_id_prefix: "req-",
    device_id_prefix: "dev-",
    command_hash_tag: "consumer.command.v1",
    approval_tag: "consumer.approval.v1",
    pins_tag: "consumer.pins.v1",
    enrol_command: "consumer-elevated enrol",
};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

#[cfg(windows)]
fn main() {
    let invalid = ServiceConfig { service_name: "", ..CONFIG };
    check(
        "an invalid configuration is refused",
        run(invalid, &[]) == Err("the service configuration is not valid".to_string()),
    );
    check(
        "an unknown command gets the usage",
        run(CONFIG, &["unknown".to_string()])
            .is_err_and(|why| why.starts_with("usage: consumer-elevated --service")),
    );
    println!("OK rightkit-elevated-service 0.1.0 (registry consumer, public API)");
}

#[cfg(not(windows))]
fn main() {
    check(
        "another platform is refused",
        run(CONFIG, &[]) == Err("consumer-elevated runs on Windows only".to_string()),
    );
    println!("OK rightkit-elevated-service 0.1.0 (registry consumer, public API)");
}
