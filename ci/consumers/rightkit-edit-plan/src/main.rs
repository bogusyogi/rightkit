use rightkit_edit_plan::ledger::{Ledger, GENESIS_HASH};
use rightkit_edit_plan::{cmd, LedgerError};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    let ledger = Ledger::open(
        std::path::Path::new("no-such-project"),
        "p",
        "consumer ledger",
    );
    let chain = ledger.verify().expect("a missing ledger is an empty one");
    check(
        "an empty ledger verifies",
        chain.ok && chain.head_hash == GENESIS_HASH,
    );
    check(
        "plan methods are named",
        cmd::METHODS.contains(&"plan.apply"),
    );
    check(
        "error codes are stable",
        LedgerError::Busy(String::new()).code() == "ledger_busy",
    );
    println!("OK rightkit-edit-plan 0.1.0 (registry consumer, public API)");
}
