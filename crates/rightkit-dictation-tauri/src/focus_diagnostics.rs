//! Content-free timing of slow macOS focus-observer work, written to the host's event log.

/// Log each slow focus-observer sample as `focus_continuity_slow_sample`. The first hook installed
/// in the process stays.
pub fn log_slow_focus_samples(sink: fn(&str, &str)) {
    rightkit_automation::desktop::set_focus_observer_diagnostic_hook(std::sync::Arc::new(
        move |phase, elapsed_ms| {
            sink(
                "focus_continuity_slow_sample",
                &sample_detail(phase, elapsed_ms),
            );
        },
    ));
}

fn sample_detail(phase: &str, elapsed_ms: u64) -> String {
    format!("phase={phase} elapsed_ms={elapsed_ms}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_sample_line_carries_only_phase_and_duration() {
        assert_eq!(
            super::sample_detail("capture", 12),
            "phase=capture elapsed_ms=12"
        );
    }
}
