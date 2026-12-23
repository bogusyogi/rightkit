use rightkit_env::{is_set, non_empty, var, var_os, vars};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    check("path is set", is_set("PATH") && var_os("PATH").is_some());
    check("an unset name reads as nothing", var("RIGHTKIT_ENV_UNSET").is_none() && non_empty("RIGHTKIT_ENV_UNSET").is_none());
    check("the list is not empty", !vars().is_empty());
    println!("OK rightkit-env 0.1.0 (registry consumer, public API)");
}
