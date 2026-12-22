//! Offline proof for `rightkit-mail-agent-cli` 0.1.0: the public API only.

use rightkit_mail_agent_cli::{contract, run, AgentCliConfig, ContractApp, ContractWording};
use rightkit_roots::mode::AppId;
use std::ffi::OsString;

const CONFIG: AgentCliConfig = AgentCliConfig {
    app: AppId::with_dir("example", "Example"),
    product_name: "Example",
    binary_name: "example-agent",
    version: "1.0.0",
    service: "example-service",
    caller: "example-caller",
    host_stems: &["example-core"],
    keychain_service: "app.example.agent",
    key_item: "Example/Agent/key",
    key_windows_account: "Agent/key",
    windows_prefix: "Example",
};

fn main() {
    let app = ContractApp {
        bundle_id: "app.example",
        platforms: &["macos"],
        licence: "free",
        wording: ContractWording::default(),
    };
    if contract(&CONFIG, &app).export().is_err() {
        eprintln!("FAIL: the contract is invalid");
        std::process::exit(1);
    }
    let cases: [(&[&str], i32); 3] = [
        (&["--version"], 0),
        (&["--dry-run", "accounts"], 0),
        (&["nonsense"], 2),
    ];
    for (args, expected) in cases {
        let argv = std::iter::once("example-agent")
            .chain(args.iter().copied())
            .map(OsString::from);
        let code = run(CONFIG, argv);
        if code != expected {
            eprintln!("FAIL: {args:?} returned {code}, expected {expected}");
            std::process::exit(1);
        }
    }
    println!("ok: contract and exit codes");
}
