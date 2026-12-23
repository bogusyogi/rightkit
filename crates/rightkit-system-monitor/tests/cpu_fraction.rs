//! The busy share between two processor time readings.
#![cfg(windows)]

use rightkit_system_monitor::windows_sensors::cpu_fraction;

#[test]
fn cpu_fraction_cases() {
    assert_eq!(cpu_fraction(None, (1, 2, 3)), None);
    assert_eq!(cpu_fraction(Some((0, 0, 0)), (50, 100, 0)), Some(0.5));
    assert_eq!(cpu_fraction(Some((0, 0, 0)), (100, 100, 0)), Some(0.0));
    assert_eq!(cpu_fraction(Some((0, 0, 0)), (0, 60, 40)), Some(1.0));
    assert_eq!(cpu_fraction(Some((5, 5, 5)), (5, 5, 5)), None);
    // Counter regression saturates to zero total rather than wrapping.
    assert_eq!(cpu_fraction(Some((9, 9, 9)), (1, 1, 1)), None);
    // Idle larger than total clamps instead of going negative.
    assert_eq!(cpu_fraction(Some((0, 0, 0)), (500, 100, 0)), Some(0.0));
}
