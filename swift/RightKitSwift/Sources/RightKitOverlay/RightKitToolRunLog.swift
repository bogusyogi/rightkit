#if os(macOS)
import Foundation

/// Runs a host's tools and keeps when one last ran.
@MainActor
public final class RightKitToolRunLog {
    public private(set) var lastRun: Date?

    public init() {}

    /// Runs `action` unless the tool is unavailable, and answers whether it ran.
    @discardableResult
    public func run(enabled: Bool, _ action: @MainActor () -> Void, now: () -> Date = Date.init) -> Bool {
        guard enabled else { return false }
        action()
        lastRun = now()
        return true
    }
}
#endif
