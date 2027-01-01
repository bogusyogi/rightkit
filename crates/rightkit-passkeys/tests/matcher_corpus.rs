//! The matcher's own table of pages, apps and relying parties: each gets the decision it names.

use rightkit_passkeys::matcher::{corpus_check, Decision, MatchPolicy, WebBinding};

#[test]
fn every_corpus_case_gets_its_named_decision() {
    corpus_check().unwrap();
}

#[test]
fn a_look_alike_page_is_refused_and_the_saved_one_is_filled() {
    let policy = MatchPolicy::default();
    let saved = WebBinding::new("https://bank.example", &[], &policy).unwrap();
    assert_eq!(
        saved.decide("https://bank.example/login", &policy),
        Decision::Fill
    );
    for page in [
        "https://bank.example.evil.example",
        "http://bank.example",
        "https://bank.example:8443",
    ] {
        assert_ne!(saved.decide(page, &policy), Decision::Fill, "{page}");
    }
}
