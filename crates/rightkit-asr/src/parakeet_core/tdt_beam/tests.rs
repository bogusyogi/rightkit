use super::*;
use std::collections::HashMap;

fn empty_bonuses() -> HashMap<usize, f32> {
    HashMap::new()
}

/// Drive `tdt_step`/`force_time_advance` for a single (width=1)
/// hypothesis against a scripted sequence of joint outputs, mirroring
/// exactly how `decode_window`'s round loop calls them. Returns the
/// final hypothesis so callers can assert on `hits`/`t`/`sym`.
fn run_width_one_tdt(
    script: &[Vec<f32>],
    nd: usize,
    durations: &[i64],
    blank: i32,
    max_symbols: usize,
    nframes: usize,
    bonuses_for_step: impl Fn(&[usize]) -> HashMap<usize, f32>,
) -> BeamHyp {
    let mut hyp = BeamHyp {
        h: vec![0.0],
        c: vec![0.0],
        last_tok: blank,
        t: 0,
        sym: 0,
        score: 0.0,
        hits: Vec::new(),
    };
    let mut call = 0usize;
    while hyp.t < nframes {
        if hyp.sym >= max_symbols {
            hyp = force_time_advance(&hyp);
            continue;
        }
        let logits = &script[call];
        call += 1;
        // Distinguishable, deterministic "new state" so tests can also
        // assert the predictor state actually advances on emission.
        let new_h = vec![hyp.h[0] + 1.0];
        let new_c = vec![hyp.c[0] + 1.0];
        let emitted: Vec<usize> = hyp.hits.iter().map(|e| e.0).collect();
        let bonuses = bonuses_for_step(&emitted);
        let children = tdt_step(
            &hyp,
            logits,
            nd,
            durations,
            blank,
            max_symbols,
            1,
            default_emit_reward(),
            0.0,
            &bonuses,
            &new_h,
            &new_c,
        );
        assert_eq!(
            children.len(),
            1,
            "width 1 must always produce exactly one child"
        );
        hyp = children.into_iter().next().unwrap();
    }
    hyp
}

/// Beam under-generation guard. A blank advances `t` by up to
/// `max(tdt_durations)` for one step's log-prob, so a path that skips
/// content reaches the end of the window in fewer steps, pays fewer
/// penalties, and can outscore the path that transcribes it. On the
/// canonical corpus that dropped the entire first window on 7 of 91
/// multi-window clips, including a 16-word opening phrase.
///
/// Here one step's logits favour blank slightly over a real token. The
/// emitting child must still come out ahead on score, because the emission
/// reward outweighs the small log-prob gap. With the reward at 0 (the
/// pre-fix behaviour) the blank child wins and the token is lost.
#[test]
fn emission_reward_outweighs_a_marginal_blank_preference() {
    let blank = 0i32;
    let durations = [0i64, 1, 2, 3, 4];
    let nd = durations.len();
    // tok logits: blank marginally ahead of token 2; duration head picks 4,
    // so a blank here would skip four frames for one cheap decision.
    let mut logits = vec![0.0f32; 4 + nd];
    logits[0] = 1.05; // blank
    logits[2] = 1.00; // real token
    logits[4 + 4] = 5.0; // duration index 4 -> jump 4 frames
    let hyp = BeamHyp {
        h: vec![0.0; 2],
        c: vec![0.0; 2],
        last_tok: blank,
        t: 0,
        sym: 0,
        score: 0.0,
        hits: Vec::new(),
    };
    let children = tdt_step(
        &hyp,
        &logits,
        nd,
        &durations,
        blank,
        5,
        2,
        default_emit_reward(),
        0.0,
        &std::collections::HashMap::new(),
        &[0.0; 2],
        &[0.0; 2],
    );
    assert_eq!(children.len(), 2, "width 2 must expand two candidates");
    let best = children
        .iter()
        .max_by(|a, b| a.score.partial_cmp(&b.score).unwrap())
        .unwrap();
    assert!(
        !best.hits.is_empty(),
        "the emitting hypothesis must win: reward {} must cover the log-prob gap, \
         otherwise a 4-frame blank jump buys a higher score than transcribing",
        default_emit_reward()
    );
    let reward = default_emit_reward();
    assert!(
        reward > 0.0,
        "DEFAULT_EMIT_REWARD must stay above 0; 0 reintroduces the dropped-window bug"
    );
}

/// The core acceptance-bar test: a scripted multi-step TDT decode
/// exercising every branch of the old greedy control flow — a dur==0
/// same-frame chain, a normal dur>0 emission, a blank frame-advance, and
/// a final emission — run through the new beam machinery at width 1.
/// The expected hits below were hand-derived from the OLD decode_window
/// semantics (argmax over tok logits, argmax over duration logits,
/// dur==0 chains at the same frame, blank leaves state untouched and
/// advances by its own predicted duration) applied to this exact script.
#[test]
fn beam_width_one_matches_greedy_tdt_chain_and_blank() {
    let blank = 5i32;
    let durations = vec![0i64, 1i64];
    let nd = durations.len();
    let max_symbols = 3usize;
    let bonuses = empty_bonuses();
    // Every call's candidate state is `current h + 1.0` — a fresh call
    // computed from whatever `hyp.h` is when it runs, so a call whose
    // result never gets applied (blank) leaves the NEXT call's base
    // value unchanged. Driving this by hand (rather than through
    // `run_width_one_tdt`) lets us assert on `hyp.h` right after the
    // blank round, before it gets overwritten by the next emission.
    let mut hyp = BeamHyp {
        h: vec![0.0],
        c: vec![0.0],
        last_tok: blank,
        t: 0,
        sym: 0,
        score: 0.0,
        hits: Vec::new(),
    };

    // Round 1 @ t=0 sym=0: tok=2, dur idx0 -> 0 frames (chain at t=0).
    let step = vec![0.1, 0.2, 5.0, 0.3, 0.4, 0.05, /*dur*/ 9.0, 0.1];
    let new_h = vec![hyp.h[0] + 1.0];
    let new_c = vec![hyp.c[0] + 1.0];
    hyp = tdt_step(
        &hyp,
        &step,
        nd,
        &durations,
        blank,
        max_symbols,
        1,
        default_emit_reward(),
        0.0,
        &bonuses,
        &new_h,
        &new_c,
    )
    .into_iter()
    .next()
    .unwrap();
    assert_eq!((hyp.t, hyp.sym, hyp.h[0]), (0, 1, 1.0));
    assert_eq!(hyp.hits, vec![(2, 0.0, 0)]);

    // Round 2 @ t=0 sym=1: tok=1, dur idx1 -> 1 frame (advance to t=1).
    let step = vec![0.1, 5.0, 0.2, 0.3, 0.4, 0.05, /*dur*/ 0.1, 9.0];
    let new_h = vec![hyp.h[0] + 1.0];
    let new_c = vec![hyp.c[0] + 1.0];
    hyp = tdt_step(
        &hyp,
        &step,
        nd,
        &durations,
        blank,
        max_symbols,
        1,
        default_emit_reward(),
        0.0,
        &bonuses,
        &new_h,
        &new_c,
    )
    .into_iter()
    .next()
    .unwrap();
    assert_eq!((hyp.t, hyp.sym, hyp.h[0]), (1, 0, 2.0));
    assert_eq!(hyp.hits, vec![(2, 0.0, 0), (1, 0.0, 1)]);

    // Round 3 @ t=1 sym=0: blank, dur idx1 -> 1 frame (advance to t=2,
    // predictor state must stay at 2.0, NOT jump to this round's 3.0
    // candidate).
    let step = vec![0.1, 0.2, 0.3, 0.4, 0.5, 9.0, /*dur*/ 0.1, 9.0];
    let new_h = vec![hyp.h[0] + 1.0]; // candidate 3.0 — must be discarded
    let new_c = vec![hyp.c[0] + 1.0];
    hyp = tdt_step(
        &hyp,
        &step,
        nd,
        &durations,
        blank,
        max_symbols,
        1,
        default_emit_reward(),
        0.0,
        &bonuses,
        &new_h,
        &new_c,
    )
    .into_iter()
    .next()
    .unwrap();
    assert_eq!(
        (hyp.t, hyp.sym, hyp.h[0]),
        (2, 0, 2.0),
        "blank must not advance predictor state"
    );
    assert_eq!(hyp.hits.len(), 2, "blank emits nothing");

    // Round 4 @ t=2 sym=0: tok=3, dur idx1 -> 1 frame (advance to t=3, done).
    let step = vec![0.1, 0.2, 0.3, 9.0, 0.4, 0.05, /*dur*/ 0.1, 9.0];
    let new_h = vec![hyp.h[0] + 1.0];
    let new_c = vec![hyp.c[0] + 1.0];
    hyp = tdt_step(
        &hyp,
        &step,
        nd,
        &durations,
        blank,
        max_symbols,
        1,
        default_emit_reward(),
        0.0,
        &bonuses,
        &new_h,
        &new_c,
    )
    .into_iter()
    .next()
    .unwrap();
    assert_eq!(hyp.t, 3);

    let expected = [(2usize, 0.0f32, 0usize), (1, 0.0, 1), (3, 0.16, 1)];
    assert_eq!(hyp.hits.len(), expected.len());
    for (got, want) in hyp.hits.iter().zip(expected.iter()) {
        assert_eq!(got.0, want.0, "token id mismatch");
        assert!(
            (got.1 - want.1).abs() < 1e-6,
            "timestamp mismatch: {} vs {}",
            got.1,
            want.1
        );
        assert_eq!(got.2, want.2, "duration-frames mismatch");
    }
}

/// TDT's `dur==0 but sym has just reached the cap` fallthrough: the old
/// code emits the token, then advances time by `dur.max(1)` anyway
/// (rather than chaining) once `sym` would no longer be `< max_symbols`.
/// (The separate top-of-loop `sym >= max_symbols` guard is dead code on
/// the TDT path in both the old and new implementations — every TDT
/// continuation already resets `sym` to 0 whenever it advances `t`, so a
/// hypothesis can never re-enter a round with a stale `sym` at the cap;
/// that guard's only live use is the plain RNN-T path, covered by
/// `rnnt_max_symbols_cap_forces_advance_without_extra_call` below.)
#[test]
fn beam_width_one_respects_max_symbols_cap() {
    let blank = 3i32;
    let durations = vec![0i64]; // every step predicts dur=0 (would chain forever without the cap)
    let nd = durations.len();
    let max_symbols = 2usize;
    let nframes = 2usize;

    // Two calls at t=0 (cap reached at sym=2), forced advance to t=1,
    // then two more calls at t=1.
    let script: Vec<Vec<f32>> = vec![
        vec![5.0, 0.1, 0.2, 0.05, /*dur*/ 9.0],
        vec![0.1, 5.0, 0.2, 0.05, /*dur*/ 9.0],
        vec![0.1, 0.2, 5.0, 0.05, /*dur*/ 9.0],
        vec![5.0, 0.1, 0.2, 0.05, /*dur*/ 9.0],
    ];

    let hyp = run_width_one_tdt(
        &script,
        nd,
        &durations,
        blank,
        max_symbols,
        nframes,
        |_emitted| empty_bonuses(),
    );

    // t=0: tok0 (dur=0,sym=1<2 chain), tok1 (dur=0, sym=2 -> NOT <2, so
    // falls through to t+=dur.max(1)=1 forced advance) -- matches old
    // "dur==0 but sym>=max_symbols" fallthrough, not the cap-guard path.
    // t=1: tok2 (dur=0,sym=1<2 chain), tok0 (dur=0,sym=2 -> advance to t=2, done).
    let expected_ids = [0usize, 1, 2, 0];
    let got_ids: Vec<usize> = hyp.hits.iter().map(|h| h.0).collect();
    assert_eq!(got_ids, expected_ids);
}

/// Context bias must apply at the hypothesis level and change the
/// width-1 pick exactly like the retired `biased_argmax` did — proving
/// `rank_top_k` + bonus reproduces that arithmetic bit for bit.
#[test]
fn beam_width_one_applies_context_bias() {
    let blank = 3i32;
    let durations = vec![1i64];
    let nd = durations.len();
    let max_symbols = 2usize;
    let nframes = 1usize;
    // Unbiased argmax would pick token 0 (5.0 beats 4.9), but token 1
    // gets a +0.2 bias bonus, which must flip the pick to token 1.
    let script: Vec<Vec<f32>> = vec![vec![5.0, 4.9, 0.1, 0.05, /*dur*/ 9.0]];

    let mut bonus = HashMap::new();
    bonus.insert(1usize, 0.2f32);
    let hyp = run_width_one_tdt(
        &script,
        nd,
        &durations,
        blank,
        max_symbols,
        nframes,
        move |_emitted| bonus.clone(),
    );

    assert_eq!(
        hyp.hits.first().map(|h| h.0),
        Some(1),
        "bias bonus must flip the pick"
    );
}

/// Beam width > 1: a hypothesis-level bias should let a two-token
/// bias-phrase completion outscore a locally-better single-token guess
/// once both tokens are accounted for — the property a per-token nudge
/// on a single greedy path can never reproduce.
#[test]
fn beam_width_two_lets_bias_phrase_win_over_two_steps() {
    let blank = 4i32;
    let durations = vec![1i64];
    let nd = durations.len();
    let max_symbols = 2usize;
    let width = 2usize;

    // Phrase tokens: [1, 2] gets bonus 3.0 for the next expected token.
    // Step 1 (t=0): token 0 slightly beats token 1 on raw logits alone
    // (5.0 vs 4.8), but token 1 is the start of the bias phrase.
    let step1 = vec![5.0, 4.8, 0.1, 0.1, /*dur*/ 9.0];
    // Step 2, expanding the "token 0" hypothesis (phrase not started):
    // no bonus applies; best available continuation is token 3.
    let step2_from_0 = vec![0.1, 0.1, 0.1, 6.0, /*dur*/ 9.0];
    // Step 2, expanding the "token 1" hypothesis (phrase prefix [1]
    // matched): token 2 gets +3.0, flipping what would otherwise lose.
    let step2_from_1 = vec![0.1, 0.1, 5.9, 0.1, /*dur*/ 9.0];

    let phrase = [1usize, 2usize];
    let bonus_for = |emitted: &[usize]| -> HashMap<usize, f32> {
        let matched = if emitted.last() == Some(&1) { 1 } else { 0 };
        let mut m = HashMap::new();
        if matched < phrase.len() {
            m.insert(phrase[matched], 3.0);
        }
        m
    };

    // Round 1: single hypothesis, expand with width=2 -> top-2 tokens by
    // raw logit are {0: 5.0, 1: 4.8+3.0=7.8} once the bias is applied
    // (bias applies from the start since emitted=[] hasn't matched yet,
    // so token 1 — phrase[0] — already gets +3.0 at step 1).
    let root = BeamHyp {
        h: vec![0.0],
        c: vec![0.0],
        last_tok: blank,
        t: 0,
        sym: 0,
        score: 0.0,
        hits: Vec::new(),
    };
    let bonuses1 = bonus_for(&[]);
    let round1 = tdt_step(
        &root,
        &step1,
        nd,
        &durations,
        blank,
        max_symbols,
        width,
        default_emit_reward(),
        0.0,
        &bonuses1,
        &[1.0],
        &[1.0],
    );
    assert_eq!(round1.len(), 2);
    // token 1 (phrase start, boosted to 7.8) must outrank token 0 (5.0).
    assert_eq!(round1[0].hits.last().map(|h| h.0), Some(1));
    assert_eq!(round1[1].hits.last().map(|h| h.0), Some(0));

    // Round 2: expand BOTH surviving hypotheses, then prune to width=2
    // by cumulative score exactly like decode_window does.
    let hyp_from_1 = &round1[0];
    let hyp_from_0 = &round1[1];
    let bonuses_from_1 = bonus_for(&[1]);
    let bonuses_from_0 = bonus_for(&[0]);
    let mut next = Vec::new();
    next.extend(tdt_step(
        hyp_from_1,
        &step2_from_1,
        nd,
        &durations,
        blank,
        max_symbols,
        width,
        default_emit_reward(),
        0.0,
        &bonuses_from_1,
        &[2.0],
        &[2.0],
    ));
    next.extend(tdt_step(
        hyp_from_0,
        &step2_from_0,
        nd,
        &durations,
        blank,
        max_symbols,
        width,
        default_emit_reward(),
        0.0,
        &bonuses_from_0,
        &[2.0],
        &[2.0],
    ));
    next.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    next.truncate(width);

    let winner = &next[0];
    assert_eq!(
        winner.hits.iter().map(|h| h.0).collect::<Vec<_>>(),
        vec![1, 2],
        "the two-token bias phrase [1,2] must win the beam over two steps"
    );
}

/// `rank_top_k` tie-break: equal scores keep the lowest original index
/// first, same convention as the retired `argmax`'s strict `>` scan.
#[test]
fn rank_top_k_ties_keep_lowest_index() {
    let logits = [1.0, 3.0, 3.0, 2.0, 3.0];
    let top = rank_top_k(&logits, &empty_bonuses(), 3);
    assert_eq!(
        top,
        vec![1, 2, 4],
        "tied scores must stay in ascending index order"
    );
}

/// `log_softmax` is a monotonic (order-preserving) transform of the raw
/// logits, so ranking by it alone (no bias) always agrees with ranking
/// the raw logits directly.
#[test]
fn log_softmax_preserves_ranking() {
    let logits = vec![0.5f32, 3.2, -1.0, 3.2, 2.9];
    let lp = log_softmax(&logits);
    let raw_rank = rank_top_k(&logits, &empty_bonuses(), logits.len());
    let mut lp_indexed: Vec<(usize, f32)> = lp.iter().copied().enumerate().collect();
    lp_indexed.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let lp_rank: Vec<usize> = lp_indexed.into_iter().map(|(i, _)| i).collect();
    assert_eq!(raw_rank, lp_rank);
}

/// Plain RNN-T (no duration head): non-blank chains at the same frame,
/// blank advances by exactly one frame with no state update.
#[test]
fn rnnt_step_chains_until_blank() {
    let blank = 2i32;
    let mut hyp = BeamHyp {
        h: vec![0.0],
        c: vec![0.0],
        last_tok: blank,
        t: 0,
        sym: 0,
        score: 0.0,
        hits: Vec::new(),
    };
    // Step 1: emit token 0 (chains, t stays 0).
    let step1 = vec![5.0, 0.1, 0.2];
    let children = rnnt_step(
        &hyp,
        &step1,
        blank,
        1,
        default_emit_reward(),
        0.0,
        &empty_bonuses(),
        &[1.0],
        &[1.0],
    );
    hyp = children.into_iter().next().unwrap();
    assert_eq!(hyp.t, 0);
    assert_eq!(hyp.hits.last().map(|h| h.0), Some(0));

    // Step 2: emit blank (advances to t=1, state must NOT update).
    let step2 = vec![0.1, 0.2, 5.0];
    let children = rnnt_step(
        &hyp,
        &step2,
        blank,
        1,
        default_emit_reward(),
        0.0,
        &empty_bonuses(),
        &[9.0],
        &[9.0],
    );
    hyp = children.into_iter().next().unwrap();
    assert_eq!(hyp.t, 1);
    assert_eq!(hyp.h[0], 1.0, "blank must not advance predictor state");
    assert_eq!(hyp.hits.len(), 1, "blank emits nothing");
}

/// Drive `rnnt_step`/`force_time_advance` for a single (width=1)
/// hypothesis, mirroring `decode_window`'s round loop for the non-TDT
/// branch (no duration head: non-blank never advances `t`, only `sym`).
fn run_width_one_rnnt(
    script: &[Vec<f32>],
    blank: i32,
    max_symbols: usize,
    nframes: usize,
) -> BeamHyp {
    let mut hyp = BeamHyp {
        h: vec![0.0],
        c: vec![0.0],
        last_tok: blank,
        t: 0,
        sym: 0,
        score: 0.0,
        hits: Vec::new(),
    };
    let mut call = 0usize;
    while hyp.t < nframes {
        if hyp.sym >= max_symbols {
            hyp = force_time_advance(&hyp);
            continue;
        }
        let logits = &script[call];
        call += 1;
        let new_h = vec![hyp.h[0] + 1.0];
        let new_c = vec![hyp.c[0] + 1.0];
        let children = rnnt_step(
            &hyp,
            logits,
            blank,
            1,
            default_emit_reward(),
            0.0,
            &empty_bonuses(),
            &new_h,
            &new_c,
        );
        assert_eq!(children.len(), 1);
        hyp = children.into_iter().next().unwrap();
    }
    hyp
}

/// Plain RNN-T has no per-step reset of `sym`, so its `max_symbols` cap
/// is enforced ENTIRELY by the top-of-round `sym >= max_symbols` guard
/// (`force_time_advance`), which must fire BEFORE spending another
/// decoder/joint call — proven here by giving the script exactly as
/// many entries as calls that should actually happen: if the guard
/// failed to intercept, the driver would index past the end of `script`
/// and panic.
#[test]
fn rnnt_max_symbols_cap_forces_advance_without_extra_call() {
    let blank = 2i32;
    let max_symbols = 2usize;
    let nframes = 2usize;
    let script: Vec<Vec<f32>> = vec![
        vec![5.0, 0.1, 0.2], // t=0 sym=0: tok0 -> sym=1
        vec![0.1, 5.0, 0.2], // t=0 sym=1: tok1 -> sym=2 == cap
        // cap guard must fire here WITHOUT consuming a 3rd script entry
        // at t=0 -- this entry is only reached at t=1, sym=0.
        vec![0.2, 0.1, 5.0], // t=1 sym=0: blank -> t=2, done
    ];
    let hyp = run_width_one_rnnt(&script, blank, max_symbols, nframes);
    assert_eq!(hyp.hits.iter().map(|h| h.0).collect::<Vec<_>>(), vec![0, 1]);
    assert_eq!(hyp.t, 2);
}

/// Reference for the pre-optimisation arithmetic: full log_softmax vector plus
/// a per-index HashMap-lookup scored vector. The optimised `tdt_step` /
/// `rank_top_k` must reproduce it bit for bit (indices, scores, hits).
#[test]
fn optimised_scoring_matches_full_log_softmax_reference_with_bias() {
    let n = 64usize;
    let nd = 3usize;
    let mut logits: Vec<f32> = (0..n + nd)
        .map(|i| ((i * 37 % 29) as f32) * 0.31 - 4.0)
        .collect();
    logits[7] = logits[9]; // exact tie
    let bonuses: HashMap<usize, f32> = HashMap::from([(9, 1.5), (20, 3.0), (1000, 9.0)]);
    let blank = (n - 1) as i32;
    let durations = [0i64, 1, 2];
    let hyp = BeamHyp {
        h: vec![0.5; 4],
        c: vec![0.25; 4],
        last_tok: blank,
        t: 3,
        sym: 0,
        score: -1.25,
        hits: vec![(5, 0.0, 1)],
    };
    let out = tdt_step(
        &hyp, &logits, nd, &durations, blank, 10, 4, default_emit_reward(), 0.0, &bonuses, &[1.0; 4], &[2.0; 4],
    );

    let tok_logits = &logits[..n];
    let lp = log_softmax(tok_logits);
    let scored: Vec<f32> = tok_logits
        .iter()
        .enumerate()
        .map(|(i, &l)| l + bonuses.get(&i).copied().unwrap_or(0.0))
        .collect();
    let want = crate::parakeet_core::top_k_indices(&scored, 4);
    assert_eq!(rank_top_k(tok_logits, &bonuses, 4), want);
    assert_eq!(out.len(), want.len());
    for (child, &tok) in out.iter().zip(&want) {
        let emit = tok as i32 != blank;
        let expect = crate::parakeet_core::score_emission(
            hyp.score,
            lp[tok],
            0.0,
            if emit { default_emit_reward() } else { 0.0 },
            bonuses.get(&tok).copied().unwrap_or(0.0),
        );
        assert_eq!(child.score.to_bits(), expect.to_bits(), "tok {tok}");
        assert_eq!(child.hits.len(), hyp.hits.len() + usize::from(emit));
    }
}
