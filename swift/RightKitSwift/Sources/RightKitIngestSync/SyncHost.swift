import Combine
import Foundation

/// One local library item as sync sees it. The body is read from `textURL` only when it uploads.
public struct IngestSyncLibraryItem: Sendable {
    public var id: UUID
    public var title: String
    public var sourceInput: String
    /// Wire kind string.
    public var kind: String
    public var createdAt: Date
    public var textURL: URL

    public init(id: UUID, title: String, sourceInput: String, kind: String, createdAt: Date, textURL: URL) {
        self.id = id
        self.title = title
        self.sourceInput = sourceInput
        self.kind = kind
        self.createdAt = createdAt
        self.textURL = textURL
    }
}

/// The host's library and job queue.
@MainActor
public protocol IngestSyncHost: AnyObject {
    /// False while the library on disk could not be read. A pass then changes nothing.
    var isSyncLibraryLoaded: Bool { get }
    /// Ids the user deleted, recorded durably when deleted, sync on or off. A published item
    /// that is missing and not listed was lost: it is never tombstoned and is fetched again.
    var syncRecordedDeletions: Set<UUID> { get }
    /// Forgets recorded deletions whose tombstones sync has stored.
    func clearSyncRecordedDeletions(_ ids: Set<UUID>) throws
    var syncLibraryItems: [IngestSyncLibraryItem] { get }
    /// Publishes the current value on subscribe, then once per library change.
    var syncLibraryChanges: AnyPublisher<Void, Never> { get }
    func hasSyncLibraryItem(_ id: UUID) -> Bool
    /// Saves a transcript that arrived from another device and returns its local id.
    func saveSynced(_ transcript: TranscriptPayload) throws -> UUID
    func deleteSyncLibraryItem(_ id: UUID) throws
    /// The Mac reported progress or failure for a request this device submitted.
    func applyMacStatus(requestID: String, status: QueueRequestStatus, detail: String?)
    /// The transcript of a Mac-run request is saved locally as `itemID`.
    func completeFromMac(requestID: String, itemID: UUID)
    /// Routes the queue's Mac-bound jobs and their cancellations to sync.
    func connectMacQueue(
        dispatch: @escaping @MainActor (_ jobID: UUID, _ input: String, _ createdAt: Date) async -> MacQueueOutcome,
        cancel: @escaping @MainActor (_ requestID: String) -> Void
    )
    /// Routes Mac-bound jobs with a pre-persisted `requestID` when available, so recovery can
    /// look up an already-submitted remote record instead of creating a duplicate.
    func connectMacQueue(
        dispatchWithRequestID: @escaping @MainActor (_ jobID: UUID, _ requestID: String?, _ input: String, _ createdAt: Date) async -> MacQueueOutcome,
        cancel: @escaping @MainActor (_ requestID: String) -> Void
    )
}

public extension IngestSyncHost {
    func connectMacQueue(
        dispatchWithRequestID: @escaping @MainActor (_ jobID: UUID, _ requestID: String?, _ input: String, _ createdAt: Date) async -> MacQueueOutcome,
        cancel: @escaping @MainActor (_ requestID: String) -> Void
    ) {
        connectMacQueue(
            dispatch: { jobID, input, createdAt in
                await dispatchWithRequestID(jobID, nil, input, createdAt)
            },
            cancel: cancel
        )
    }
}
