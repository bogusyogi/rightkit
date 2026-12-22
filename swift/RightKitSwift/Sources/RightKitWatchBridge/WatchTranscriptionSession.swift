import Foundation

/// What the watch-recording inbox currently holds, for the host to word.
public enum WatchInboxSummary: Equatable, Sendable {
    case ready
    case pending(count: Int, lastError: String?)
    case synced(processed: Int, noSpeech: Int, failed: Int)

    public init(_ status: WatchRecordingStatus?) {
        guard let status else { self = .ready; return }
        if status.pendingCount > 0 {
            let error = status.lastError.flatMap { $0.isEmpty ? nil : $0 }
            self = .pending(count: status.pendingCount, lastError: error)
        } else if status.processedCount + status.noSpeechCount + status.terminalFailureCount > 0 {
            self = .synced(processed: status.processedCount, noSpeech: status.noSpeechCount,
                           failed: status.terminalFailureCount)
        } else {
            self = .ready
        }
    }
}

public enum WatchTranscriptionOutcome<Prepared> {
    case processed(String, Prepared?, modelWaitMS: Int, totalMS: Int)
    case noSpeech(String)
    case terminal(String, reason: String)
    case deferred(String, error: String, waitingForModel: Bool)
}

public struct WatchTranscriptionFailure: LocalizedError, Equatable, Sendable {
    public enum Kind: Sendable, Equatable { case modelRequired, notSaved }
    public let kind: Kind
    public let errorDescription: String?
    public init(kind: Kind, message: String) { self.kind = kind; self.errorDescription = message }
}

/// Drains received watch recordings through a host's transcription & save steps, tracking the
/// time each attempt spent decoding & waiting for the model. Audio stays pending until saved.
@MainActor
public final class WatchTranscriptionSession<Prepared> {
    public typealias Prepare = @MainActor (WatchReceivedRecording, URL, [String: Any]) async throws -> Prepared
    /// Returns false when the transcript was not saved; the recording then stays pending.
    public typealias Commit = @MainActor (WatchReceivedRecording, Prepared) throws -> Bool
    public typealias Report = @MainActor (WatchTranscriptionOutcome<Prepared>) -> Void

    private let storage: WatchRecordingStorage
    private let maximumTransientRetries: Int
    private let modelRequired: WatchTranscriptionFailure
    private let notSaved: WatchTranscriptionFailure
    private let isNoSpeech: (Error) -> Bool
    private let prepare: Prepare
    private let commit: Commit
    private let report: Report
    private var startedAt: [String: CFAbsoluteTime] = [:]
    private var modelWait: [String: Int] = [:]
    private var committed: [String: Prepared] = [:]

    private lazy var processor = WatchRecordingProcessor<Prepared>(
        storage: storage,
        maximumTransientRetries: maximumTransientRetries,
        classify: { [unowned self] error in
            if let failure = error as? WatchTranscriptionFailure, failure.kind == .modelRequired {
                return .modelRequired
            }
            return MainActor.assumeIsolated { self.isNoSpeech(error) } ? .noSpeech : .transient
        },
        prepare: { [unowned self] record, url, metadata in
            self.startedAt[record.id] = self.startedAt[record.id] ?? CFAbsoluteTimeGetCurrent()
            return try await self.prepare(record, url, metadata)
        },
        commit: { [unowned self] record, prepared in
            guard try self.commit(record, prepared) else { throw self.notSaved }
            self.committed[record.id] = prepared
        },
        notify: { [unowned self] event in
            MainActor.assumeIsolated { self.handle(event) }
        }
    )

    public init(storage: WatchRecordingStorage, maximumTransientRetries: Int = 2,
                modelRequiredMessage: String, notSavedMessage: String,
                isNoSpeech: @escaping (Error) -> Bool,
                prepare: @escaping Prepare, commit: @escaping Commit, report: @escaping Report) {
        self.storage = storage
        self.maximumTransientRetries = maximumTransientRetries
        self.modelRequired = WatchTranscriptionFailure(kind: .modelRequired, message: modelRequiredMessage)
        self.notSaved = WatchTranscriptionFailure(kind: .notSaved, message: notSavedMessage)
        self.isNoSpeech = isNoSpeech
        self.prepare = prepare
        self.commit = commit
        self.report = report
    }

    /// Thrown by the host's `prepare` when no speech model is available yet.
    public var modelRequiredFailure: WatchTranscriptionFailure { modelRequired }

    public func addModelWait(_ milliseconds: Int, for id: String) {
        modelWait[id, default: 0] += milliseconds
    }

    /// Time since the first attempt started, less the time spent waiting for the model.
    public func decodeMS(for id: String) -> Int {
        let started = startedAt[id] ?? CFAbsoluteTimeGetCurrent()
        return max(0, Int((CFAbsoluteTimeGetCurrent() - started) * 1_000) - (modelWait[id] ?? 0))
    }

    public func processPending() async throws -> WatchRecordingDrainResult {
        try await processor.processPending()
    }

    /// `processPending` for callers that only show the inbox status: a failure becomes the
    /// stored last error.
    public func processPendingRecordingFailure() async {
        do {
            _ = try await processor.processPending()
        } catch {
            storage.lastError = error.localizedDescription
        }
    }

    private func handle(_ event: WatchRecordingProcessingEvent) {
        switch event {
        case let .processed(id):
            let prepared = committed.removeValue(forKey: id)
            let started = startedAt.removeValue(forKey: id)
            let waited = modelWait.removeValue(forKey: id) ?? 0
            report(.processed(id, prepared, modelWaitMS: waited,
                              totalMS: started.map { Int((CFAbsoluteTimeGetCurrent() - $0) * 1_000) } ?? 0))
        case let .terminal(id, reason):
            clearAttempt(id)
            report(reason == "no_speech" ? .noSpeech(id) : .terminal(id, reason: reason))
        case let .deferred(id, error):
            clearAttempt(id)
            report(.deferred(id, error: error, waitingForModel: error == modelRequired.errorDescription))
        }
    }

    private func clearAttempt(_ id: String) {
        startedAt.removeValue(forKey: id)
        modelWait.removeValue(forKey: id)
        committed.removeValue(forKey: id)
    }
}
