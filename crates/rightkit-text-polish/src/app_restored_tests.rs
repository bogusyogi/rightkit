//! Vocabulary store rules and learning suggestions from edits.

mod vocab_learning {
    use crate::vocab_learn::{suggestion_candidates, Suggestion};

    fn s(term: &str, heard_as: &str) -> Suggestion {
        Suggestion {
            term: term.into(),
            heard_as: heard_as.into(),
        }
    }

    #[test]
    fn extracts_proper_noun_corrections_from_edits() {
        let cands = suggestion_candidates(
            "the whisper flow team shipped acmenote integration",
            "the Wispr Flow team shipped AcmeNote integration",
        );
        assert_eq!(
            cands,
            vec![s("Wispr Flow", "whisper flow"), s("AcmeNote", "acmenote")]
        );
        // pure sentence-casing / punctuation edits produce nothing
        assert!(suggestion_candidates("hello there.", "Hello there!").is_empty());
        // common-word capitalization beside an insert is noise (stoplisted)
        assert!(suggestion_candidates("send it monday", "send it on Monday").is_empty());
        // mid-sentence TitleCase on a NON-common word is a name correction
        assert_eq!(
            suggestion_candidates("meet priya at noon", "meet Priya at noon"),
            vec![s("Priya", "priya")]
        );
        // real correction survives elsewhere in an insert-bearing edit
        assert_eq!(
            suggestion_candidates(
                "send the whisper flow doc monday",
                "send the Wispr Flow doc on Monday"
            ),
            vec![s("Wispr Flow", "whisper flow")]
        );
        // long rewrites (different content) produce nothing
        assert!(suggestion_candidates("send it monday", "totally different text").is_empty());
    }

    #[test]
    fn boundary_and_adversarial_cases() {
        // insert adjacent to a MixedCase fix still surfaces the fix
        assert_eq!(
            suggestion_candidates("the acmenote app", "the new AcmeNote app"),
            vec![s("AcmeNote", "acmenote")]
        );
        // CaseFix-only run emits per token: "wispr" is a non-stoplisted TitleCase
        // brand (suggests), "flow" is stoplisted (does not) — so only "Wispr".
        assert_eq!(
            suggestion_candidates("the wispr flow rocks", "the Wispr Flow rocks"),
            vec![s("Wispr", "wispr")]
        );
        // trailing-edge (last token) correction
        assert_eq!(
            suggestion_candidates("we use scrapegraph", "we use ScrapeGraph"),
            vec![s("ScrapeGraph", "scrapegraph")]
        );
        // leading-edge (first token) correction
        assert_eq!(
            suggestion_candidates("mailright is fast", "MailRight is fast"),
            vec![s("MailRight", "mailright")]
        );
        // stoplisted brand word (single, lowercased common) never suggests
        assert!(suggestion_candidates("use whisper for asr", "use Whisper for asr").is_empty());
        assert!(suggestion_candidates("cut me some slack", "cut me some Slack").is_empty());
        // sentence-initial TitleCase is not a correction
        assert!(suggestion_candidates("monday works", "Monday works").is_empty());
        // punctuation-only difference is not a correction
        assert!(suggestion_candidates("ship it", "ship it.").is_empty());
        // deletion adjacent to a replace: replace still surfaces, deletion ignored
        assert_eq!(
            suggestion_candidates("ping the whisper flow please", "ping the Wispr Flow"),
            vec![s("Wispr Flow", "whisper flow")]
        );
        // pure insertion produces nothing (added words are not corrections)
        assert!(suggestion_candidates("ship it friday", "please ship it on friday").is_empty());
        // pure deletion produces nothing
        assert!(suggestion_candidates("please ship it now", "ship it now").is_empty());
        // empty inputs are safe
        assert!(suggestion_candidates("", "anything").is_empty());
        assert!(suggestion_candidates("anything", "").is_empty());
        // unicode words don't panic and casing fix still works
        assert_eq!(
            suggestion_candidates("café meeting with priya", "café meeting with Priya"),
            vec![s("Priya", "priya")]
        );
        // sound-alike phrase (edit distance within budget) surfaces
        assert_eq!(
            suggestion_candidates("book the squarespace site", "book the Squarespace site"),
            vec![s("Squarespace", "squarespace")]
        );
        // 3-token replace run cap: a 4-token contiguous replace is over budget → dropped,
        // but here it also trips the rewrite guard (all content changed)
        assert!(suggestion_candidates("aaa bbb ccc ddd", "Www Xxx Yyy Zzz").is_empty());
        // rewrite guard: >40% of tokens changed → nothing
        assert!(
            suggestion_candidates("one two three four five", "one two three Foo Bar").is_empty()
        );
    }
}

mod vocabulary_store_rules {
    use crate::vocabulary::*;

    #[test]
    fn validate_rejects_empty_too_long_and_newlines() {
        assert!(validate("").is_err());
        assert!(validate("   ").is_err());
        assert!(validate(&"a".repeat(201)).is_err());
        assert!(validate("a\nb").is_err());
        assert!(validate("hello world").is_ok());
    }

    #[test]
    fn normalize_trims() {
        assert_eq!(normalize("  hello  "), "hello");
    }

    #[test]
    fn add_assigns_ids_and_rejects_case_insensitive_dupes() {
        let mut s = VocabularyStore::default();
        let a = s.add("Parakeet", 100).unwrap();
        assert_eq!(a.id, 1);
        assert_eq!(s.next_id, 2);
        // case-insensitive duplicate rejected
        assert!(s.add("parakeet", 200).is_err());
        let b = s.add("Cloudflare", 300).unwrap();
        assert_eq!(b.id, 2);
        assert_eq!(s.entries.len(), 2);
    }

    #[test]
    fn remove_reports_whether_it_removed() {
        let mut s = VocabularyStore::default();
        s.add("term", 1).unwrap();
        let id = s.entries[0].id;
        assert!(s.remove(id));
        assert!(!s.remove(id));
        assert!(s.entries.is_empty());
    }

    #[test]
    fn import_skips_existing_invalid_and_empty() {
        let mut s = VocabularyStore::default();
        s.add("existing", 1).unwrap();
        let added = s.import(
            vec![
                "existing".into(), // dup -> skip
                "  ".into(),       // empty -> skip
                "a".repeat(201),   // too long -> skip
                "fresh".into(),    // added
            ],
            500,
        );
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].term, "fresh");
        assert_eq!(added[0].created_at_ms, 500);
    }

    #[test]
    fn import_dedupes_within_one_batch() {
        // The same term repeated in a single import must be added once, not once
        // per occurrence (case-insensitive).
        let mut store = VocabularyStore::default();
        let added = store.import(
            vec![
                "Kubernetes".into(),
                "kubernetes".into(),
                "KUBERNETES".into(),
            ],
            10,
        );
        assert_eq!(added.len(), 1, "in-batch duplicates must collapse to one");
        assert_eq!(store.entries.len(), 1);
    }

    #[test]
    fn add_with_sounds_like_roundtrips_and_reads_legacy_json() {
        let mut store = VocabularyStore::default();
        let entry = store
            .add_with_aliases("Wispr Flow", vec!["whisper flow".into()], 1)
            .unwrap();
        assert_eq!(entry.sounds_like, vec!["whisper flow"]);

        let legacy: VocabularyEntry =
            serde_json::from_str(r#"{"id":1,"term":"AcmeNote","created_at_ms":0}"#).unwrap();
        assert!(legacy.sounds_like.is_empty());
    }

    #[test]
    fn single_common_word_is_not_a_safe_sound_alike() {
        let mut store = VocabularyStore::default();
        let entry = store
            .add_with_aliases("Slack", vec!["slack".into()], 1)
            .unwrap();
        assert!(entry.sounds_like.is_empty());
    }

    #[test]
    fn suggest_all_dedupes_and_increments_seen() {
        use crate::vocab_learn::Suggestion;
        let mut store = VocabularyStore::default();
        let a = store.suggest_all(
            vec![Suggestion {
                term: "AcmeNote".into(),
                heard_as: "acmenote".into(),
            }],
            100,
        );
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].seen, 1);
        // Same term again bumps `seen`, doesn't add a row.
        let b = store.suggest_all(
            vec![Suggestion {
                term: "AcmeNote".into(),
                heard_as: "acmenote".into(),
            }],
            200,
        );
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].seen, 2);
        assert_eq!(store.suggestions().len(), 1);
    }

    #[test]
    fn accept_suggestion_merges_alias_into_existing_term() {
        use crate::vocab_learn::Suggestion;
        let mut store = VocabularyStore::default();
        store.add("AcmeNote", 1).unwrap();
        store.suggest_all(
            vec![Suggestion {
                term: "acmenote".into(),
                heard_as: "acme note".into(),
            }],
            2,
        );
        let entry = store.accept_suggestion("acmenote", 3).unwrap();
        assert_eq!(entry.term, "AcmeNote");
        assert_eq!(entry.sounds_like, vec!["acme note".to_string()]);
        assert!(store.suggestions().is_empty());
    }

    #[test]
    fn dismiss_suggestion_removes_only_the_named_term() {
        use crate::vocab_learn::Suggestion;
        let mut store = VocabularyStore::default();
        store.suggest_all(
            vec![
                Suggestion {
                    term: "A".into(),
                    heard_as: "a".into(),
                },
                Suggestion {
                    term: "B".into(),
                    heard_as: "b".into(),
                },
            ],
            1,
        );
        assert!(store.dismiss_suggestion("a"));
        assert_eq!(store.suggestions().len(), 1);
        assert_eq!(store.suggestions()[0].term, "B");
    }
}
