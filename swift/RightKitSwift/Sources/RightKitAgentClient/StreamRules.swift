#if !os(watchOS)
import Foundation
import os

enum StreamFrame: Sendable {
    case keepAlive
    case resync(afterSeq: Int, oldestAvailableSeq: Int?, highWaterMark: Int?)
    case event(ProtocolEvent)
    case malformed
}

enum StreamFrameParser {
    static func parse(_ data: Data) -> StreamFrame {
        guard !data.isEmpty else { return .keepAlive }
        guard let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else {
            return .malformed
        }
        switch object["$kind"] as? String {
        case "keepAlive":
            return .keepAlive
        case "streamResyncRequired":
            return .resync(
                afterSeq: integer(object["afterSeq"]) ?? 0,
                oldestAvailableSeq: integer(object["oldestAvailableSeq"]),
                highWaterMark: integer(object["highWaterMark"])
            )
        default:
            guard let event = try? JSONDecoder().decode(ProtocolEvent.self, from: data) else { return .malformed }
            return .event(event)
        }
    }

    private static func integer(_ value: Any?) -> Int? {
        (value as? NSNumber)?.intValue
    }
}

struct ReplayPage: Decodable {
    let events: [ProtocolEvent]
    let next: Int
    let complete: Bool
}

enum StreamBounds {
    static let deadAfterSeconds: TimeInterval = 45
    static let replayPageLimit = 200
    static var deadStreamText: String { AgentClient.configuration.text.deadStream }
    static var notLiveText: String { AgentClient.configuration.text.notLive }
}

final class ProgressClock: Sendable {
    private let last = OSAllocatedUnfairLock(initialState: ContinuousClock.now)

    func touch() {
        last.withLock { $0 = ContinuousClock.now }
    }

    func idleSeconds() -> Double {
        let idle = last.withLock { ContinuousClock.now - $0 }
        let parts = idle.components
        return Double(parts.seconds) + Double(parts.attoseconds) / 1e18
    }
}

final class StreamCursor: Sendable {
    private let value: OSAllocatedUnfairLock<Int>

    init(_ start: Int) {
        value = OSAllocatedUnfairLock(initialState: start)
    }

    var current: Int {
        value.withLock { $0 }
    }

    func advance(to seq: Int) {
        value.withLock { $0 = max($0, seq) }
    }
}

struct StreamIdleError: Error, Sendable {}

enum StreamDeadline {
    static func run(
        boundSeconds: TimeInterval,
        clock: ProgressClock,
        pump: @escaping @Sendable () async throws -> Void
    ) async throws {
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { try await pump() }
            group.addTask {
                do {
                    while true {
                        try await Task.sleep(for: .seconds(1))
                        if clock.idleSeconds() >= boundSeconds { throw StreamIdleError() }
                    }
                } catch is CancellationError {
                    return
                }
            }
            defer { group.cancelAll() }
            try await group.next()
        }
    }
}

final class OneShotFlag: Sendable {
    private let raised = OSAllocatedUnfairLock(initialState: false)

    func raise() {
        raised.withLock { $0 = true }
    }

    var isRaised: Bool {
        raised.withLock { $0 }
    }
}

final class NotLiveRegistry: Sendable {
    static let shared = NotLiveRegistry()

    private let ids = OSAllocatedUnfairLock(initialState: Set<String>())

    func contains(_ id: String) -> Bool {
        ids.withLock { $0.contains(id) }
    }

    func insert(_ id: String) {
        ids.withLock { _ = $0.insert(id) }
    }

    func remove(_ id: String) {
        ids.withLock { _ = $0.remove(id) }
    }
}

struct NotLiveBody: Decodable {
    let error: String
    let resumable: Bool?

    static func matches(_ data: Data) -> Bool {
        guard let body = try? JSONDecoder().decode(NotLiveBody.self, from: data) else { return false }
        return body.error == "session_not_live"
    }
}
#endif
