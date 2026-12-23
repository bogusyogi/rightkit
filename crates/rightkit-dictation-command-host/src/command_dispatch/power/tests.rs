#![cfg(any(target_os = "windows", target_os = "macos"))]

use super::*;

#[test]
fn spawn_owned_detached_reports_a_missing_program() {
    assert!(spawn_owned_detached("definitely-not-a-real-program-xyz", &[], true).is_err());
}

#[test]
fn dispatch_power_unknown_op_is_bad_power_op() {
    let result = dispatch_power("teleport_to_mars");
    assert!(result.is_err());
    assert_eq!(result.unwrap_err().code, "E_BAD_POWER_OP");
}

#[test]
fn destructive_power_disabled_by_default() {
    assert!(!destructive_power_enabled());
}
