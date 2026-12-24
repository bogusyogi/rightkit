use rightkit_spend_cost::{
    CostError, Scope, DISPATCH_UNITS, INFRA_UNITS, PRICE_MAX_AGE_DAYS, PRICE_UNITS,
};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn scope(venture: &str, channel: &str) -> Scope {
    Scope {
        venture: venture.to_string(),
        channel: channel.to_string(),
        account: "main".to_string(),
    }
}

fn main() {
    check(
        "two different venture and channel pairs give two ledger keys",
        scope("a/b", "c").ledger_key() == "a%2Fb/c" && scope("a", "b/c").ledger_key() == "a/b%2Fc",
    );
    check(
        "every dispatch and infrastructure unit is a price unit",
        DISPATCH_UNITS
            .iter()
            .chain(INFRA_UNITS.iter())
            .all(|unit| PRICE_UNITS.contains(unit)),
    );
    check("a price qualifies for 60 days", PRICE_MAX_AGE_DAYS == 60);
    let zero = CostError::ZeroEstimate {
        route_id: "route".to_string(),
    };
    check("a zero estimate is bad input", zero.code() == "bad_input");
    check(
        "an offline refusal has its own code",
        CostError::Offline { wire_request: false }.code() == "offline_refused",
    );
    check(
        "a channel the app does not store is a foreign scope",
        CostError::ForeignScope(scope("v", "c")).code() == "foreign_scope",
    );
}
