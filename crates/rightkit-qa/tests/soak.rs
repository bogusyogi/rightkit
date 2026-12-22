//! The soak samples this test process, which really allocates during the active phase.

use rightkit_qa::evidence::Bundle;
use rightkit_qa::soak::{self, Phase, Soak, SoakFailure, SoakTarget};
use std::time::Duration;

#[test]
fn growth_budget_and_short_phases_fail_a_soak_of_a_real_process() {
    let dir = std::env::temp_dir().join(format!("rightkit-qa-soak-{}", std::process::id()));
    let config = Soak {
        idle: Duration::from_millis(300),
        active: Duration::from_millis(600),
        interval: Duration::from_millis(20),
        max_slope_bytes_per_min: 1 << 30,
    };
    let target = SoakTarget {
        name: "test-process".into(),
        pid: std::process::id(),
        budget_bytes: 1,
    };
    let mut held = Vec::new();
    let report = soak::run(&config, &[target], &dir, |_| {
        if held.len() < 32 {
            held.push(std::hint::black_box(vec![1u8; 8 << 20]));
        }
        Ok(())
    })
    .unwrap();

    let process = &report.processes[0];
    assert!(!report.passed());
    assert!(process.peak_footprint_bytes > (8 << 20));
    assert!(process.failures.iter().any(|f| matches!(
        f,
        SoakFailure::OverBudget {
            budget_bytes: 1,
            ..
        }
    )));
    assert!(process.failures.iter().any(|f| matches!(
        f,
        SoakFailure::Growth {
            phase: Phase::Active,
            ..
        }
    )));
    assert!(process
        .failures
        .contains(&SoakFailure::PhaseTooShort { phase: Phase::Idle }));

    let mut bundle = Bundle::new("soak-test", std::env::consts::OS, "run-1").unwrap();
    report.record(&mut bundle).unwrap();
    assert!(bundle.artifacts.iter().any(|a| a.name == "memory-soak"));
    assert_eq!(bundle.checks[0].name, "memory-soak");
    drop(held);
    std::fs::remove_dir_all(&dir).unwrap();
}
