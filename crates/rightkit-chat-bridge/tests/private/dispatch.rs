//! `send` broadcasts only when the selector leads; inside the message it is words.

use super::*;

#[test]
fn a_selector_after_the_chat_name_is_text_and_broadcasts_nothing() {
    let words = ["desk on here", "use", "--all", "here"].map(String::from);
    match parse_send(words.to_vec()) {
        Ok((picks, parsed)) => {
            assert!(picks.is_empty(), "the message was broadcast");
            assert_eq!(parsed.positional, words);
        }
        Err(why) => assert!(why.contains("unknown option --all"), "{why}"),
    }
}
