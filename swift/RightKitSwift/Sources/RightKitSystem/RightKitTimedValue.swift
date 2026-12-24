import Foundation

/// A value made again once it is older than its lifetime.
public struct RightKitTimedValue<Value> {
    private var held: (at: Date, value: Value)?

    public init() {}

    public mutating func value(lifetime: TimeInterval, now: Date = Date(), _ make: () -> Value) -> Value {
        if let held, now.timeIntervalSince(held.at) < lifetime { return held.value }
        let value = make()
        held = (now, value)
        return value
    }

    public mutating func forget() { held = nil }
}

extension RightKitTimedValue: Sendable where Value: Sendable {}

/// A value fetched off the main thread, and again once it is older than its lifetime.
@MainActor
public final class RightKitBackgroundValue<Value: Equatable & Sendable> {
    public private(set) var value: Value
    private let lifetime: TimeInterval
    private let fetch: @Sendable () -> Value
    private let changed: () -> Void
    private var fetchedAt: Date?
    private var fetching = false

    /// `fetch` may block; `changed` is called when it answered something new.
    public init(
        _ initial: Value, lifetime: TimeInterval, fetch: @escaping @Sendable () -> Value,
        changed: @escaping () -> Void
    ) {
        value = initial
        self.lifetime = lifetime
        self.fetch = fetch
        self.changed = changed
    }

    public func refreshIfStale() {
        if let fetchedAt, Date().timeIntervalSince(fetchedAt) < lifetime { return }
        guard !fetching else { return }
        fetching = true
        Task { [weak self, fetch] in
            let found = await Task.detached(priority: .utility) { fetch() }.value
            guard let self else { return }
            self.fetching = false
            self.fetchedAt = Date()
            guard found != self.value else { return }
            self.value = found
            self.changed()
        }
    }
}
