use rightkit_asr::parakeet_core::{
    log_softmax, prune_global_stable, prune_time_synchronous_stable, score_emission,
    BeamHypothesis, MACOS_POST_C0239763_EMIT_REWARD,
};

#[test]
fn emission_reward_is_an_explicit_score_term() {
    let without = score_emission(-1.0, -0.7, -0.2, 0.0, 0.0);
    let with = score_emission(-1.0, -0.7, -0.2, MACOS_POST_C0239763_EMIT_REWARD, 0.0);
    assert!((with - without - 0.15).abs() < 1e-6);
}

#[test]
fn global_pruning_is_stable_for_equal_scores() {
    let hs = vec![
        BeamHypothesis {
            tokens: vec![1],
            score: -1.0,
            t: 2,
            last_token: 1,
            state: (),
            ordinal: 5,
        },
        BeamHypothesis {
            tokens: vec![2],
            score: -1.0,
            t: 1,
            last_token: 2,
            state: (),
            ordinal: 3,
        },
        BeamHypothesis {
            tokens: vec![3],
            score: -2.0,
            t: 1,
            last_token: 3,
            state: (),
            ordinal: 1,
        },
    ];
    let kept = prune_global_stable(hs, 2);
    assert_eq!(kept[0].tokens, vec![2]);
    assert_eq!(kept[1].tokens, vec![1]);
}

#[test]
fn time_synchronous_pruning_does_not_compare_different_t_groups() {
    let hs = vec![
        BeamHypothesis {
            tokens: vec![1],
            score: -0.1,
            t: 4,
            last_token: 1,
            state: (),
            ordinal: 0,
        },
        BeamHypothesis {
            tokens: vec![2],
            score: -0.2,
            t: 4,
            last_token: 2,
            state: (),
            ordinal: 1,
        },
        BeamHypothesis {
            tokens: vec![3],
            score: -2.0,
            t: 5,
            last_token: 3,
            state: (),
            ordinal: 2,
        },
        BeamHypothesis {
            tokens: vec![4],
            score: -3.0,
            t: 5,
            last_token: 4,
            state: (),
            ordinal: 3,
        },
    ];
    let kept = prune_time_synchronous_stable(hs, 1);
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().any(|h| h.t == 4 && h.tokens == vec![1]));
    assert!(kept.iter().any(|h| h.t == 5 && h.tokens == vec![3]));
}

#[test]
fn log_softmax_is_normalized() {
    let lp = log_softmax(&[1.0, 2.0, 3.0]);
    let p: f32 = lp.iter().map(|x| x.exp()).sum();
    assert!((p - 1.0).abs() < 1e-5);
}

#[test]
fn duration_cap_is_explicitly_an_index_cap() {
    use rightkit_asr::parakeet_core::ModelSemantics;
    let model = ModelSemantics::new(99, vec![0, 1, 2, 4, 8]);
    assert_eq!(model.duration_for_index(4, Some(2)), Some((2, 2)));
    assert_eq!(model.duration_for_index(4, None), Some((4, 8)));
}
