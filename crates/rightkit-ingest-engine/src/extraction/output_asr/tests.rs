use super::parse_whisper_word_tokens;

/// Both stored shapes yield word tokens: the shared runtime's top-level `words`, and the older
/// per-segment `timestamps` arrays.
#[test]
fn word_tokens_read_from_both_whisper_json_shapes() {
    let shared = r#"{"transcription":[{"text":"Hi there","offsets":{"from":0,"to":900}}],
        "words":[{"text":"Hi","start":0.0,"end":0.4},{"text":"there","start":0.4,"end":0.9}]}"#;
    let tokens = parse_whisper_word_tokens(&Some(shared.to_string())).unwrap();
    assert_eq!(tokens.len(), 2);
    assert_eq!(
        (tokens[1].text.as_str(), tokens[1].start, tokens[1].end),
        ("there", 0.4, 0.9)
    );

    let older = r#"{"transcription":[{"timestamps":[["Hi",0.0,0.4]]}]}"#;
    assert_eq!(
        parse_whisper_word_tokens(&Some(older.to_string()))
            .unwrap()
            .len(),
        1
    );
}
