import Foundation

/// One time budget shared by a run of Accessibility calls, in uptime nanoseconds.
struct AccessibilityBudget {
    /// Less than this is not worth a call, and a timeout that rounds to 0 restores the system default.
    private static let floor: UInt64 = 2_000_000

    let total: UInt64
    let perCall: UInt64
    let started: UInt64

    /// The messaging timeout in seconds for a call starting `now`, or nil when the budget is used up.
    func timeout(at now: UInt64) -> Float? {
        let elapsed = now - started
        guard elapsed < total, total - elapsed >= Self.floor else { return nil }
        return Float(min(perCall, total - elapsed)) / 1_000_000_000
    }
}
