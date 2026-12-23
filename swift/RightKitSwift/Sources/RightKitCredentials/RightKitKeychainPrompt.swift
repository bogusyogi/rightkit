import Foundation

public final class RightKitPromptPermission: @unchecked Sendable {
    public static let window: TimeInterval = 60

    private let now: () -> Date
    private var owedUntil: Date?
    private let lock = NSLock()

    public init(now: @escaping () -> Date = Date.init) {
        self.now = now
    }

    public func grant() {
        lock.lock()
        owedUntil = now().addingTimeInterval(Self.window)
        lock.unlock()
    }

    public var isOwed: Bool {
        lock.lock()
        defer { lock.unlock() }
        guard let until = owedUntil else { return false }
        return now() < until
    }

    public func take() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard let until = owedUntil else { return false }
        owedUntil = nil
        return now() < until
    }
}

public final class RightKitKeychainRefusal: @unchecked Sendable {
    private let defaults: UserDefaults?
    private let key: String
    private var inMemory = false
    private let lock = NSLock()

    public init(key: String, defaults: UserDefaults?) {
        self.key = "keychainRefused." + key
        self.defaults = defaults
    }

    public var isRefused: Bool {
        lock.lock()
        defer { lock.unlock() }
        return defaults?.bool(forKey: key) ?? inMemory
    }

    public func set(_ refused: Bool) {
        lock.lock()
        defer { lock.unlock() }
        if let defaults {
            if refused { defaults.set(true, forKey: key) } else { defaults.removeObject(forKey: key) }
        } else {
            inMemory = refused
        }
    }
}

public enum RightKitKeychainGate {
    private static let lock = NSLock()

    public static func serialized<T>(_ body: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body()
    }
}
