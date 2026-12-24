use rightkit_media_services::{Hub, Registry};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    let text = r#"{"defaults":{},"services":[
        {"id":"a","name":"A","home":"https://a.example/","allow":["a.example"]}]}"#;
    let registry = Registry::parse(text);
    check("a valid registry parses", registry.is_ok());
    if let Ok(registry) = registry {
        let hub = Hub::new(registry);
        check(
            "nothing is warm at the start",
            hub.next_deadline().is_none(),
        );
    }
    println!("OK rightkit-media-services 0.1.0 (registry consumer, public API)");
}
