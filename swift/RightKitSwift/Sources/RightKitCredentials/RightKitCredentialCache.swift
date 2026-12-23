import Foundation

public final class RightKitCredentialCache<Credential>: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Credential?
    private var attemptedStamp: Date?
    private var attemptedAt: Date?
    private var lastError: Error?

    private let isExpired: (Credential) -> Bool
    private let recheckAfter: TimeInterval
    private let retryAfterFailure: TimeInterval
    private let now: () -> Date
    private let isPermanentFailure: (Error) -> Bool

    public init(recheckAfter: TimeInterval = 5 * 60,
         retryAfterFailure: TimeInterval = 5 * 60,
         now: @escaping () -> Date = Date.init,
         isPermanentFailure: @escaping (Error) -> Bool = { _ in false },
         isExpired: @escaping (Credential) -> Bool) {
        self.recheckAfter = recheckAfter
        self.retryAfterFailure = retryAfterFailure
        self.now = now
        self.isPermanentFailure = isPermanentFailure
        self.isExpired = isExpired
    }

    public func value(itemModifiedAt: () -> Date? = { nil },
               reload: () throws -> Credential) throws -> Credential {
        lock.lock()
        let held = stored
        let askedStamp = attemptedStamp
        let askedAt = attemptedAt
        let failure = lastError
        lock.unlock()

        if let held, !isExpired(held) { return held }

        let current = itemModifiedAt()

        let alreadyAsked: Bool
        if let current, let askedStamp, current == askedStamp {
            if let failure, !isPermanentFailure(failure) {
                alreadyAsked = askedAt.map { now().timeIntervalSince($0) < retryAfterFailure } ?? false
            } else {
                alreadyAsked = true
            }
        } else if let current, let askedStamp {
            alreadyAsked = false
        } else if let askedAt {
            let wait = failure == nil ? recheckAfter : retryAfterFailure
            alreadyAsked = now().timeIntervalSince(askedAt) < wait
        } else {
            alreadyAsked = false
        }

        if alreadyAsked {
            if let held { return held }
            if let failure { throw failure }
        }

        do {
            let fresh = try reload()
            lock.lock()
            stored = fresh
            attemptedStamp = current
            attemptedAt = now()
            lastError = nil
            lock.unlock()
            return fresh
        } catch {
            lock.lock()
            attemptedStamp = current
            attemptedAt = now()
            lastError = error
            lock.unlock()
            throw error
        }
    }

    public var held: Credential? {
        lock.lock(); defer { lock.unlock() }
        return stored
    }

    public func forget() {
        lock.lock()
        stored = nil
        attemptedStamp = nil
        attemptedAt = nil
        lastError = nil
        lock.unlock()
    }
}
