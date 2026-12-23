// Registry consumer of rightkit-a11y-win 0.1.0.

#[cfg(windows)]
fn main() {
    use rightkit_a11y_win::{get_object, square, Element, Kind, Tree};

    let _entry_point = get_object;
    let mut tree = Tree::new();
    let bounds = square((10.0, 10.0), 5.0, (100, 200));
    tree.add(None, Element::new("button", Kind::Button, bounds));
    let help = tree.last_mut().map(|element| {
        element.attrs.push(("state".to_string(), "on".to_string()));
        element.help()
    });
    if help.as_deref() != Some("state=on") || bounds != [105, 205, 115, 215] {
        eprintln!("FAIL: element tree");
        std::process::exit(1);
    }
    println!("ok: element tree, help text and bounds");
    println!("OK rightkit-a11y-win 0.1.0 (registry consumer, UI Automation)");
}

#[cfg(not(windows))]
fn main() {
    println!("skip: rightkit-a11y-win requires Windows");
}
