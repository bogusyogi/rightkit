use rightkit_sys::{heap, process, thread};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    thread::low_priority();
    let scope = heap::enter(1);
    drop(scope);
    check("an allocator that is not installed counts nothing", heap::usage().is_none());
    check("the handle count is read", !cfg!(any(windows, target_os = "macos", target_os = "linux")) || process::handle_count().is_some());
    println!("OK rightkit-sys 0.1.0 (registry consumer, public API)");
}
