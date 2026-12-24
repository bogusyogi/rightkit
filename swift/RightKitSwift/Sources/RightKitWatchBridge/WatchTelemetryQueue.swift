import Foundation
#if os(iOS) || os(watchOS)
import WatchConnectivity
#endif

/// Holds watch telemetry until the user's transfer switch is on and the session is active, keeping
/// the newest `limit` events.
public final class WatchTelemetryQueue: @unchecked Sendable {
    private let pendingKey: String
    private let enabledKey: String
    private let limit: Int
    private let defaults: UserDefaults
    private let transfer: ([[String: Any]]) -> Bool
    private let lock = NSLock()

    /// `transfer` returns false when nothing could be handed over, which keeps the events.
    public init(
        pendingKey: String,
        enabledKey: String,
        limit: Int = 200,
        defaults: UserDefaults = .standard,
        transfer: @escaping ([[String: Any]]) -> Bool
    ) {
        self.pendingKey = pendingKey
        self.enabledKey = enabledKey
        self.limit = limit
        self.defaults = defaults
        self.transfer = transfer
    }

    #if os(iOS) || os(watchOS)
    /// A transfer that queues each event as user info under `payloadKey`.
    public static func userInfoTransfer(payloadKey: String) -> ([[String: Any]]) -> Bool {
        { payloads in
            guard WCSession.isSupported() else { return false }
            let session = WCSession.default
            guard session.activationState == .activated else { return false }
            for payload in payloads {
                session.transferUserInfo([payloadKey: payload])
            }
            return true
        }
    }
    #endif

    public func record(_ event: String, fields: [String: Any] = [:], bundle: Bundle = .main) {
        var payload = fields
        payload["event"] = event
        payload["watch_app_version"] = bundle.object(
            forInfoDictionaryKey: "CFBundleShortVersionString"
        ) as? String ?? "unknown"
        payload["watch_app_build"] = bundle.object(
            forInfoDictionaryKey: "CFBundleVersion"
        ) as? String ?? "unknown"
        payload["watch_timestamp"] = ISO8601DateFormatter().string(from: Date())

        guard JSONSerialization.isValidJSONObject(payload) else { return }

        lock.lock()
        defer { lock.unlock() }
        var pending = loadPending()
        pending.append(payload)
        if pending.count > limit { pending.removeFirst(pending.count - limit) }
        savePending(pending)
        flushLocked()
    }

    public func flushPending() {
        lock.lock()
        defer { lock.unlock() }
        flushLocked()
    }

    public func setTransferEnabled(_ enabled: Bool) {
        lock.lock()
        defaults.set(enabled, forKey: enabledKey)
        if enabled { flushLocked() }
        lock.unlock()
    }

    private func flushLocked() {
        guard defaults.bool(forKey: enabledKey) else { return }
        let pending = loadPending()
        guard !pending.isEmpty else { return }
        guard transfer(pending) else { return }
        savePending([])
    }

    private func loadPending() -> [[String: Any]] {
        guard let data = defaults.data(forKey: pendingKey),
              let decoded = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]]
        else { return [] }
        return decoded
    }

    private func savePending(_ pending: [[String: Any]]) {
        guard let data = try? JSONSerialization.data(withJSONObject: pending, options: [.sortedKeys]) else { return }
        defaults.set(data, forKey: pendingKey)
    }
}

/// A persisted "scene is active" flag: still set at the next launch means the last run was killed
/// while on screen.
public final class WatchSessionMarker: @unchecked Sendable {
    private let key: String
    private let defaults: UserDefaults
    private let lock = NSLock()
    private var started = false

    public init(key: String, defaults: UserDefaults = .standard) {
        self.key = key
        self.defaults = defaults
    }

    public func register(previousSessionTerminated: () -> Void) {
        lock.lock()
        guard !started else {
            lock.unlock()
            return
        }
        started = true
        let previousSessionWasActive = defaults.bool(forKey: key)
        defaults.set(false, forKey: key)
        lock.unlock()

        if previousSessionWasActive { previousSessionTerminated() }
    }

    /// ``register(previousSessionTerminated:)`` for a host that reports the kill. watchOS gives no reason,
    /// so the class is unknown and memory pressure cannot be ruled out.
    public func registerReportingTermination(record: (_ event: String, _ fields: [String: Any]) -> Void) {
        register {
            record("watch_previous_session_terminated", [
                "termination_class": "unknown",
                "possible_memory_pressure": true,
            ])
        }
    }

    public func setActive(_ isActive: Bool) {
        lock.lock()
        defaults.set(isActive, forKey: key)
        lock.unlock()
    }
}
