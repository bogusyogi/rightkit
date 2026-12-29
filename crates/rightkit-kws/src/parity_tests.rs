//! Model-free edge cases for the keyword graph, keyword list, symbol table and fbank.
//! The Sherpa reference parity tests need fixture and model files this crate does not carry.

use std::sync::Arc;

use super::context_graph::{ContextGraph, ROOT};
use super::fbank::{FbankConfig, FbankTables, OnlineFbank};
use super::keywords::{encode_keywords, SymbolTable};
use super::math::Math;

#[test]
fn repeated_keyword_takes_the_later_phrase_and_threshold_and_the_larger_boost() {
    let ids = vec![vec![5, 6], vec![5, 6]];
    let phrases = vec!["A".to_string(), "B".to_string()];
    let g = ContextGraph::new(&ids, 1.0, 0.25, &[1.0, 2.0], &phrases, &[0.1, 0.2]);
    let (s1, a) = g.forward_one_step(ROOT, 5);
    let (s2, b) = g.forward_one_step(a, 6);
    assert_eq!(s1, 2.0);
    // Token score 2 plus the end node's output score (node score 4).
    assert_eq!(s2, 6.0);
    let end = g.state(g.matched(b).unwrap());
    assert_eq!(
        (end.phrase.as_str(), end.ac_threshold, end.level),
        ("B", 0.2, 2)
    );
}

#[test]
fn keyword_ending_inside_a_longer_one_matches_at_its_own_end() {
    let ids = vec![vec![5, 6], vec![5, 6, 7]];
    let phrases = vec!["SHORT".to_string(), "LONG".to_string()];
    let g = ContextGraph::new(&ids, 1.0, 0.25, &[], &phrases, &[]);
    let (s1, a) = g.forward_one_step(ROOT, 5);
    let (s2, b) = g.forward_one_step(a, 6);
    let (s3, c) = g.forward_one_step(b, 7);
    assert_eq!((s1, s2, s3), (1.0, 3.0, 4.0));
    assert_eq!(g.matched(a), None);
    assert_eq!(g.state(g.matched(b).unwrap()).phrase, "SHORT");
    assert_eq!(g.state(g.matched(c).unwrap()).phrase, "LONG");
    assert_eq!(g.state(c).level, 3);
}

#[test]
fn unknown_token_at_the_root_stays_at_the_root_without_score() {
    let g = ContextGraph::new(&[vec![5, 6]], 1.0, 0.25, &[], &[], &[]);
    assert_eq!(g.forward_one_step(ROOT, 9), (0.0, ROOT));
    assert_eq!(g.matched(ROOT), None);
}

#[test]
fn blank_keyword_lines_encode_as_empty_keywords() {
    // EncodeBase pushes one id list per line, empty lines included.
    let symbols = SymbolTable::parse("<blk> 0\nZ 3\nEH1 4\nF 5\nER0 6\n").unwrap();
    let k = encode_keywords("Z EH1\n\nF ER0 @FER\n", &symbols).unwrap();
    assert_eq!(k.ids, vec![vec![3, 4], vec![], vec![5, 6]]);
    assert_eq!(k.phrases, vec![String::new(), String::new(), "FER".into()]);
    // An empty keyword adds no node: the first token of the next one starts at the root.
    let g = ContextGraph::new(&k.ids, 1.0, 0.25, &k.scores, &k.phrases, &k.thresholds);
    let (_, a) = g.forward_one_step(ROOT, 5);
    let (_, b) = g.forward_one_step(a, 6);
    assert_eq!(g.state(g.matched(b).unwrap()).phrase, "FER");
}

#[test]
fn tokens_table_reads_a_bare_id_as_the_space_token_and_keeps_the_first_duplicate() {
    let t = SymbolTable::parse("<blk> 0\n7\nA 1\nA 2\nB 1\n").unwrap();
    assert_eq!(t.id(" "), Some(7));
    assert_eq!(t.symbol(7), " ");
    assert_eq!(t.id("A"), Some(1));
    assert_eq!(t.symbol(1), "A");
    assert_eq!(t.symbol(2), "A");
    assert_eq!(t.symbol(99), "");
}

#[test]
fn fbank_refuses_audio_after_input_finished() {
    let mut f = OnlineFbank::new(Arc::new(
        FbankTables::new(&FbankConfig::default(), Math::new(false)).unwrap(),
    ));
    f.accept_waveform(&[0.1; 1_000]).unwrap();
    let before = f.num_frames_ready();
    f.input_finished();
    assert!(
        f.num_frames_ready() > before,
        "flush releases the tail frames"
    );
    assert!(f.accept_waveform(&[0.1; 160]).is_err());
}
