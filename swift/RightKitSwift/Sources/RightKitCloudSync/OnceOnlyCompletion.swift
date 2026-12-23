import Foundation

/// Calls a system completion handler exactly once, whichever caller gets there first.
public final class OnceOnlyCompletion<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var completed = false
    private let handler: (Value) -> Void

    public init(_ handler: @escaping (Value) -> Void) {
        self.handler = handler
    }

    public func finish(_ value: Value) {
        lock.lock()
        defer { lock.unlock() }
        guard !completed else { return }
        completed = true
        handler(value)
    }
}
