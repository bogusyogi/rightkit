use std::collections::{BTreeMap, BTreeSet};

use rightkit_db::rusqlite::Connection;
use rightkit_text_gate::{
    clean_policy, require_pass, CitedProof, GateError, GateHost, GateNames, GatePolicyBody,
    GateRequired, Scope, SCHEMA,
};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

/// A host with the one channel `v/c/a` and no proofs.
struct OneChannel;

impl GateHost for OneChannel {
    fn require_scope(&self, _: &Connection, scope: &Scope) -> Result<(), GateError> {
        if scope.venture == "v" && scope.channel == "c" && scope.account == "a" {
            Ok(())
        } else {
            Err(GateError::new("foreign_scope", "no such channel"))
        }
    }
    fn cited_proofs(
        &self,
        _: &Connection,
        _: &Scope,
        _: &BTreeSet<String>,
    ) -> Result<BTreeMap<String, CitedProof>, GateError> {
        Ok(BTreeMap::new())
    }
}

const NAMES: GateNames = GateNames {
    rule_set_prefix: "consumer",
    citation_rule: "consumer.claim_citation",
    number_rule: "consumer.unannotated_number",
    percent_units: &["percent"],
    put_policy_command: "policy put",
};

fn body(banned: &str) -> GatePolicyBody {
    GatePolicyBody {
        banned_phrases: vec![banned.to_string()],
        stock_openers: vec!["in today".to_string()],
        min_words: 1,
        dash_max_per_100_words_milli: 1_000,
        semicolon_max_per_100_words_milli: 1_000,
        variance_min_milli: 1_000,
        variance_min_sentences: 3,
        tricolon_max_per_100_sentences_milli: 10_000,
        tricolon_min_sentences: 3,
        required: GateRequired::default(),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    check(
        "a policy is stored with its phrases trimmed",
        clean_policy(&NAMES, body("  game changer ")).map(|p| p.banned_phrases)
            == Ok(vec!["game changer".to_string()]),
    );
    check(
        "an empty banned phrase is refused",
        clean_policy(&NAMES, body(" ")).is_err(),
    );

    let conn = Connection::open_in_memory()?;
    conn.execute_batch(
        "CREATE TABLE channels (venture TEXT, channel TEXT, account TEXT,
         PRIMARY KEY (venture, channel, account));",
    )?;
    conn.execute_batch(SCHEMA)?;
    let code = |account: &str, text: &str| {
        let scope = Scope {
            venture: "v".to_string(),
            channel: "c".to_string(),
            account: account.to_string(),
        };
        require_pass(&conn, &OneChannel, &NAMES, &scope, "script-1", text, &[])
            .err()
            .map(|refusal| refusal.code)
    };
    check(
        "a scope with no policy passes nothing",
        code("a", "A plain line.") == Some("policy_missing"),
    );
    check(
        "a channel the host does not store is refused",
        code("other", "A plain line.") == Some("foreign_scope"),
    );
    check(
        "an empty text is refused",
        code("a", " ") == Some("bad_input"),
    );
    Ok(())
}
