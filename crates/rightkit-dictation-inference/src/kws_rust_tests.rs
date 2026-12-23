use super::*;

#[test]
fn onset_samples_are_exact_multiples_of_the_feature_shift() {
    let estimate = |feature_frame| rust_kws::OnsetEstimate {
        feature_frame,
        seconds: feature_frame as f32 * 0.01,
    };
    assert_eq!(onset_sample(16_000, estimate(275)), 16_000 + 275 * 160);
    assert_eq!(onset_sample(7, estimate(-3)), 7);
    // Emission frame t is feature frame 4t: the same sample the timestamp path gives.
    for t in [0, 1, 73, 131, 999] {
        assert_eq!(
            onset_sample(0, estimate(4 * t)),
            seconds_to_samples(round_timestamp(0.04 * t as f32))
        );
    }
}

#[test]
fn timestamps_round_to_two_decimals() {
    // Two decimals; frame 3 is 0.120000005 as f32 either way.
    assert_eq!(round_timestamp(0.04 * 3.0), 0.12);
    assert_eq!(round_timestamp(1.004_999), 1.0);
    assert_eq!(round_timestamp(0.0), 0.0);
    assert_eq!(round_timestamp(7.6), 7.6);
}
