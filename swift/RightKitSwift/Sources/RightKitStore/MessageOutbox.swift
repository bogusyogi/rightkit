import CryptoKit
import Foundation
import RightKitFS
import RightKitJobQueue

public struct OutboxMessage: Codable, Equatable, Sendable {
    public let nonce: String
    public let text: String

    public init(nonce: String, text: String) {
        self.nonce = nonce
        self.text = text
    }
}

public struct OutboxEntry: Identifiable, Equatable, Sendable {
    public let id: String
    public let nonce: String
    public let text: String
    public let inFlight: Bool
}

public struct OutboxControls: Codable, Equatable, Sendable {
    public var paused = false
    public var removed: Set<String> = []

    public init(paused: Bool = false, removed: Set<String> = []) {
        self.paused = paused
        self.removed = removed
    }
}

public enum MessageOutbox {
    public static let directory = "Outbox"
    public static let claimLeaseSeconds: TimeInterval = 10

    public static func queue(for scope: ComposerDraftScope, root: RightKitAppRoot?) -> JobQueue<OutboxMessage>? {
        guard let root else { return nil }
        guard let url = try? root.path("\(directory)/\(digest(for: scope)).json") else { return nil }
        return try? JobQueue<OutboxMessage>(fileURL: url, maxAttempts: Int.max)
    }

    public static func controls(for scope: ComposerDraftScope) -> OutboxControls {
        guard let data = UserDefaults.standard.data(forKey: controlsKey(for: scope)),
              let controls = try? JSONDecoder().decode(OutboxControls.self, from: data)
        else { return OutboxControls() }
        return controls
    }

    public static func save(_ controls: OutboxControls, for scope: ComposerDraftScope) {
        let key = controlsKey(for: scope)
        if controls == OutboxControls() {
            UserDefaults.standard.removeObject(forKey: key)
        } else if let data = try? JSONEncoder().encode(controls) {
            UserDefaults.standard.set(data, forKey: key)
        }
    }

    private static func controlsKey(for scope: ComposerDraftScope) -> String {
        "outbox.controls.\(digest(for: scope))"
    }

    private static func digest(for scope: ComposerDraftScope) -> String {
        let identity = Data("\(scope.daemonID)\u{0}\(scope.sessionID)".utf8)
        return SHA256.hash(data: identity).map { String(format: "%02x", $0) }.joined()
    }

    public static func entries(_ jobs: [JobRecord<OutboxMessage>], removing removed: Set<String>) -> [OutboxEntry] {
        jobs.compactMap { job in
            guard !removed.contains(job.payload.nonce) else { return nil }
            switch job.state {
            case .queued:
                return OutboxEntry(id: job.id, nonce: job.payload.nonce, text: job.payload.text, inFlight: false)
            case .claimed:
                return OutboxEntry(id: job.id, nonce: job.payload.nonce, text: job.payload.text, inFlight: true)
            case .done, .failed:
                return nil
            }
        }
    }

    public static func earliestLeaseExpiry(_ jobs: [JobRecord<OutboxMessage>]) -> Date? {
        jobs.compactMap(\.claimLeaseUntil).min()
    }
}
