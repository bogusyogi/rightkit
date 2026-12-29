#if canImport(UIKit) && !os(watchOS)
import Combine
import Foundation
import RightKitIngest

/// ``IngestSyncHost`` over RightKitIngest's own library and queue.
@MainActor
public final class IngestStoreSyncHost: IngestSyncHost {
    private let artifacts: ArtifactStore
    private let queue: QueueStore
    private let unavailableMessage: @MainActor (MacQueueUnavailable) -> String

    /// `unavailableMessage` words why a Mac-bound job could not be queued, as the queue row shows it.
    public init(
        artifacts: ArtifactStore,
        queue: QueueStore,
        unavailableMessage: @escaping @MainActor (MacQueueUnavailable) -> String
    ) {
        self.artifacts = artifacts
        self.queue = queue
        self.unavailableMessage = unavailableMessage
    }

    public var isSyncLibraryLoaded: Bool { artifacts.loadState.isLoaded }

    public var syncRecordedDeletions: Set<UUID> { artifacts.recordedDeletions }

    public func clearSyncRecordedDeletions(_ ids: Set<UUID>) throws {
        try artifacts.clearRecordedDeletions(ids)
    }

    public var syncLibraryItems: [IngestSyncLibraryItem] {
        artifacts.artifacts.map { artifact in
            IngestSyncLibraryItem(
                id: artifact.id,
                title: artifact.title,
                sourceInput: artifact.sourceInput,
                kind: artifact.kind.rawValue,
                createdAt: artifact.createdAt,
                textURL: artifacts.textFileURL(for: artifact)
            )
        }
    }

    public var syncLibraryChanges: AnyPublisher<Void, Never> {
        artifacts.$artifacts.map { _ in () }.eraseToAnyPublisher()
    }

    public func hasSyncLibraryItem(_ id: UUID) -> Bool { artifacts.artifact(id: id) != nil }

    public func saveSynced(_ transcript: TranscriptPayload) throws -> UUID {
        let outcome = JobOutcome(
            title: transcript.title ?? JobLabel.label(forInput: transcript.source),
            text: transcript.text,
            kind: JobKind(rawValue: transcript.kind ?? "") ?? .unknown,
            sourceInput: transcript.source
        )
        let artifactID = UUID(uuidString: transcript.id) ?? UUID()
        return try artifacts.save(outcome: outcome, job: Job(input: transcript.source, kind: outcome.kind), id: artifactID).id
    }

    public func deleteSyncLibraryItem(_ id: UUID) throws {
        if let artifact = artifacts.artifact(id: id) { try artifacts.delete(artifact) }
    }

    public func applyMacStatus(requestID: String, status: QueueRequestStatus, detail: String?) {
        let mapped: MacRequestStatus
        switch status {
        case .queued: mapped = .queued
        case .running: mapped = .running
        case .failed: mapped = .failed
        case .cancelled: mapped = .cancelled
        case .done: mapped = .done
        }
        queue.applyMacStatus(requestID: requestID, status: mapped, detail: detail)
    }

    public func completeFromMac(requestID: String, itemID: UUID) {
        guard let artifact = artifacts.artifact(id: itemID) else { return }
        queue.completeFromMac(requestID: requestID, artifact: artifact)
    }

    public func connectMacQueue(
        dispatch: @escaping @MainActor (_ jobID: UUID, _ input: String, _ createdAt: Date) async -> MacQueueOutcome,
        cancel: @escaping @MainActor (_ requestID: String) -> Void
    ) {
        connectMacQueue(
            dispatchWithRequestID: { jobID, _, input, createdAt in
                await dispatch(jobID, input, createdAt)
            },
            cancel: cancel
        )
    }

    public func connectMacQueue(
        dispatchWithRequestID: @escaping @MainActor (_ jobID: UUID, _ requestID: String?, _ input: String, _ createdAt: Date) async -> MacQueueOutcome,
        cancel: @escaping @MainActor (_ requestID: String) -> Void
    ) {
        queue.macDispatcher = { [unavailableMessage] job in
            switch await dispatchWithRequestID(job.id, job.macRequestID, job.input, job.createdAt) {
            case .queued(let requestID): return .queued(requestID: requestID)
            case .unavailable(let reason): return .unavailable(message: unavailableMessage(reason))
            }
        }
        queue.macCancelHandler = cancel
    }
}
#endif
