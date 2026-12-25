import Foundation

/// Phase of the one dictation shared between an app and its extensions. Raw values are persisted.
public enum DictationPhase: String, Codable, Equatable, Sendable {
    case idle
    case starting
    case recording
    case stopping
    case transcribing
    case ready
    case failed
    case cancelled
}

/// Persisted cross-process dictation snapshot. Property names are the stored JSON keys.
public struct DictationSnapshot: Codable, Equatable, Sendable, RevisionedState {
    public var revision: UInt64
    public var sessionID: String?
    public var phase: DictationPhase
    public var startedAt: Date?
    public var updatedAt: Date
    public var micLevel: Double?
    public var acknowledgedRequestID: UUID?
    public var resultID: UUID?
    public var errorCode: String?

    public init() {
        self.init(
            revision: 0,
            sessionID: nil,
            phase: .idle,
            startedAt: nil,
            updatedAt: Date(),
            micLevel: nil,
            acknowledgedRequestID: nil,
            resultID: nil,
            errorCode: nil
        )
    }

    public init(
        revision: UInt64 = 0,
        sessionID: String? = nil,
        phase: DictationPhase = .idle,
        startedAt: Date? = nil,
        updatedAt: Date = Date(),
        micLevel: Double? = nil,
        acknowledgedRequestID: UUID? = nil,
        resultID: UUID? = nil,
        errorCode: String? = nil
    ) {
        self.revision = revision
        self.sessionID = sessionID
        self.phase = phase
        self.startedAt = startedAt
        self.updatedAt = updatedAt
        self.micLevel = micLevel
        self.acknowledgedRequestID = acknowledgedRequestID
        self.resultID = resultID
        self.errorCode = errorCode
    }

    public var isActiveWork: Bool {
        switch phase {
        case .starting, .recording, .stopping, .transcribing:
            return true
        case .idle, .ready, .failed, .cancelled:
            return false
        }
    }
}

public enum RecordingControlState: Equatable {
    case idle
    case recording(sessionID: String)
    case busy(sessionID: String, phase: DictationPhase)

    public var isRecording: Bool {
        if case .recording = self { return true }
        return false
    }

    public var isBusy: Bool {
        switch self {
        case .idle: return false
        case .recording: return false
        case .busy: return true
        }
    }

    public var isActive: Bool { isRecording || isBusy }

    /// `value` while nothing is recording or finishing, else nil.
    public func whenIdle<Value>(_ value: Value) -> Value? {
        if case .idle = self { return value }
        return nil
    }

    public var sessionID: String? {
        switch self {
        case .idle: return nil
        case let .recording(sessionID), let .busy(sessionID, _): return sessionID
        }
    }
}

public enum RecordingStateResolver {
    public static let defaultActiveAge: TimeInterval = 2 * 60

    /// `leaseTTL` is how long a saved owner lease counts as live.
    public static func resolve(
        snapshot: DictationSnapshot?,
        ownerLease: AppGroupOwnerLease?,
        leaseTTL: TimeInterval,
        localIsRecording: Bool = false,
        localSessionID: String? = nil,
        now: Date = Date(),
        activeAge: TimeInterval = RecordingStateResolver.defaultActiveAge
    ) -> RecordingControlState {
        if localIsRecording {
            return .recording(sessionID: localSessionID ?? "local")
        }
        guard let snapshot, let sessionID = snapshot.sessionID else { return .idle }
        switch snapshot.phase {
        case .recording:
            guard let ownerLease,
                  ownerLease.sessionID == sessionID,
                  ownerLease.isLive(at: now, ttl: leaseTTL) else { return .idle }
            return .recording(sessionID: sessionID)
        case .starting, .stopping, .transcribing:
            if let ownerLease, ownerLease.sessionID == sessionID, !ownerLease.ownerProcessMayExist {
                return .idle
            }
            let leaseIsLive = ownerLease?.sessionID == sessionID && ownerLease?.isLive(at: now, ttl: leaseTTL) == true
            let age = now.timeIntervalSince(snapshot.updatedAt)
            guard leaseIsLive || (age >= 0 && age <= activeAge) else { return .idle }
            return .busy(sessionID: sessionID, phase: snapshot.phase)
        case .idle, .ready, .failed, .cancelled:
            return .idle
        }
    }
}

/// The dictation snapshot in one App Group, written under the group's cross-process lock.
public struct DictationStateStore: Sendable {
    private let store: RevisionedStateStore<DictationSnapshot>
    private let writeFailed: @Sendable (Error) -> Void

    public init(configuration: AppGroupConfiguration, key: String,
                writeFailed: @escaping @Sendable (Error) -> Void = { _ in }) {
        store = RevisionedStateStore(configuration: configuration, key: key)
        self.writeFailed = writeFailed
    }

    public var snapshot: DictationSnapshot? { store.snapshot }

    @discardableResult
    public func write(_ mutate: (inout DictationSnapshot) -> Void) -> Bool {
        do {
            _ = try store.write(mutate)
            return true
        } catch {
            writeFailed(error)
            return false
        }
    }

    public func resetIfStale(coordinatorIsWorking: Bool, ownerLeaseIsLive: Bool = false) {
        guard let current = snapshot,
              current.isActiveWork,
              !coordinatorIsWorking,
              !ownerLeaseIsLive else { return }
        write { snap in
            snap.phase = .idle
            snap.sessionID = nil
            snap.startedAt = nil
            snap.micLevel = nil
            snap.errorCode = nil
        }
    }
}
