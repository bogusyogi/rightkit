// Registry consumer of rightkit-agent-alerts 0.1.0.

use rightkit_agent_alerts::{Meter, Watcher};

fn main() {
    let full = Meter {
        key: "session",
        label: "Session",
        fraction: 1.0,
        resets_at: None,
        weekly: false,
        counted: true,
    };
    if !Watcher::default()
        .observe(Some(full), &[full], 0, false)
        .is_empty()
    {
        eprintln!("FAIL: first sight raised an event");
        std::process::exit(1);
    }
    println!("OK rightkit-agent-alerts 0.1.0 (registry consumer)");
}
