import Foundation

/// A bounded, thread-safe cache that drops the oldest insertion first.
public final class RenderCache<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var storage: [String: Value] = [:]
    private var insertionOrder: [String] = []
    private let maxEntries: Int

    public init(maxEntries: Int) {
        self.maxEntries = max(32, maxEntries)
    }

    public func value(for key: String) -> Value? {
        lock.lock()
        defer { lock.unlock() }
        return storage[key]
    }

    public func insert(_ value: Value, for key: String) {
        lock.lock()
        defer { lock.unlock() }

        let isNewKey = storage[key] == nil
        storage[key] = value
        if isNewKey {
            insertionOrder.append(key)
        }

        while insertionOrder.count > maxEntries {
            let removedKey = insertionOrder.removeFirst()
            storage[removedKey] = nil
        }
    }

    public func clear() {
        lock.lock()
        defer { lock.unlock() }
        storage.removeAll()
        insertionOrder.removeAll()
    }
}
