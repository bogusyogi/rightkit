//! Audio end-to-end coverage that runs without a microphone, FFmpeg or a model file.

#![cfg(feature = "capture")]

use rightkit_audio::capture::StreamResampler;

#[test]
fn resampler_keeps_the_target_length_and_finite_output() {
    let mut resampler = StreamResampler::new(48_000, 16_000).unwrap();
    let input: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.01).sin()).collect();
    let output = resampler.process_offline(&input).unwrap();
    assert!((output.len() as isize - 16_000).unsigned_abs() < 64);
    assert!(output.iter().all(|sample| sample.is_finite()));
}
