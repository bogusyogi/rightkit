use rightkit_measure::{Operation, Tier, Window, report};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    let mut window = Window {
        w: 60,
        ..Window::default()
    };
    window.merge(&Window {
        w: 60,
        ..Window::default()
    });
    check("merged windows add their seconds", window.w == 120);
    check("an empty operation has no percentile", Operation::default().percentile(95).is_none());
    check("tiers widen", Tier::Minute.width_ms() < Tier::Hour.width_ms());
    check("the own-cost report covers the window", report::own(&[window])["coveredSeconds"] == 120);
    println!("OK rightkit-measure 0.1.0 (registry consumer, public API)");
}
