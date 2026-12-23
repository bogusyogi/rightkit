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
    var syncLibraryItems: [IngestSyncLibraryItem] { get }
    /// Publishes the current value on subscribe, then once per library change.
    var syncLibraryChanges: AnyPublisher<Void, Never> { get }
    func hasSyncLibraryItem(_ id: UUID) -> Bool
    /// Saves a transcript that arrived from another device and returns its local id.
    func saveSynced(_ transcript: TranscriptPayload) throws -> UUID
    func deleteSyncLibraryItem(_ id: UUID)
    /// The Mac reported progress or failure for a request this device submitted.
    func applyMacStatus(requestID: String, status: QueueRequestStatus, detail: String?)
    /// The transcript of a Mac-run request is saved locally as `itemID`.
    func completeFromMac(requestID: String, itemID: UUID)
    /// Routes the queue's Mac-bound jobs and their cancellations to sync.
    func connectMacQueue(
        dispatch: @escaping @MainActor (_ jobID: UUID, _ input: String, _ createdAt: Date) async -> MacQueueOutcome,
        cancel: @escaping @MainActor (_ requestID: String) -> Void
    )
}
