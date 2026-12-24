import Foundation

/// What a ``HostEngineLink`` asks the host to log.
public enum HostEngineNotice: Sendable, Equatable {
    /// Attached, with the number of attaches since the last notice.
    case attached(count: Int)
    /// A call failed. The class is 1 not attached, 2 starting, 3 delivery unknown, 4 timeout, 5 anything else.
    case callFailed(class: Int, retryable: Bool)
}

/// A ``ResidentEngineLink`` for a host whose engine supervisor lives on the main actor. Attaches and
/// failure classes are each reported at most once per `quietFor`.
@MainActor
public final class HostEngineLink {
    private let healthy: @MainActor () -> Bool
    private let quietFor: TimeInterval
    private let note: @MainActor (HostEngineNotice) -> Void
    private let link: ResidentEngineLink
    private var attachesSinceNote = 0
    private var lastAttachNote: Date?
    private var failureNoted: [Int: Date] = [:]

    public init(
        healthy: @escaping @MainActor () -> Bool, quietFor: TimeInterval = 600,
        note: @escaping @MainActor (HostEngineNotice) -> Void,
        makeEngine: @escaping @Sendable () -> AttachedEngine
    ) {
        self.healthy = healthy
        self.quietFor = quietFor
        self.note = note
        link = ResidentEngineLink(wanted: { true }, healthy: { true }, makeEngine: makeEngine)
    }

    public var isAvailable: Bool { healthy() }

    private func current() -> AttachedEngine? {
        guard isAvailable else {
            detach()
            return nil
        }
        let fresh = !link.isAttached
        let engine = link.current()
        if fresh { noteAttach() }
        return engine
    }

    public func subscribe(_ topics: [String]) -> AsyncThrowingStream<EngineEvent, Error>? {
        current()?.subscribe(topics)
    }

    public func detach() { link.detach() }

    public func call(_ method: String, params: Data) async throws -> Data {
        guard let engine = current() else {
            noteFailure(.engineOff)
            throw EngineError.engineOff
        }
        do {
            return try await engine.call(method, params: params)
        } catch let error as EngineError {
            noteFailure(error)
            throw error
        }
    }

    /// The answer as a JSON object; anything else throws the `protocol` error.
    public nonisolated func object(_ method: String, _ params: [String: Any] = [:]) async throws -> sending [String: Any] {
        let body = try JSONSerialization.data(withJSONObject: params)
        let data = try await call(method, params: body)
        guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw EngineError(code: "protocol", message: "the engine answered something else", retryable: false)
        }
        return object
    }

    /// The answer as any JSON value, or nil when the call failed.
    public nonisolated func value(_ method: String, _ params: [String: Any] = [:]) async -> sending Any? {
        guard let body = try? JSONSerialization.data(withJSONObject: params),
              let data = try? await call(method, params: body) else { return nil }
        return try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
    }

    /// The answer as a JSON object, or nil when the call failed or answered something else.
    public nonisolated func reply(_ method: String, _ params: [String: Any] = [:]) async -> sending [String: Any]? {
        await value(method, params) as? [String: Any]
    }

    private func noteAttach() {
        attachesSinceNote += 1
        let now = Date()
        if let last = lastAttachNote, now.timeIntervalSince(last) < quietFor { return }
        note(.attached(count: attachesSinceNote))
        attachesSinceNote = 0
        lastAttachNote = now
    }

    private func noteFailure(_ error: EngineError) {
        let code = Self.failureClass(error.code)
        let now = Date()
        if let last = failureNoted[code], now.timeIntervalSince(last) < quietFor { return }
        failureNoted[code] = now
        note(.callFailed(class: code, retryable: error.retryable))
    }

    nonisolated static func failureClass(_ code: String) -> Int {
        switch code {
        case "engine_off": return 1
        case "engine_starting": return 2
        case "delivery_unknown": return 3
        case "timeout": return 4
        default: return 5
        }
    }
}
