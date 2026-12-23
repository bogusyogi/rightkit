fn main() {
    println!("cargo:rerun-if-env-changed=RIGHTKIT_CONTEXT_HOST_NAME");
    println!(
        "cargo:rustc-env=RIGHTKIT_CONTEXT_HOST_TITLE={}",
        std::env::var("RIGHTKIT_CONTEXT_HOST_NAME").unwrap_or_else(|_| "the app".into())
    );
}
