#if !os(watchOS)
import Foundation
import Observation

/// One session's audit log, each event numbered by its position. A failed read keeps what was shown.
@MainActor
@Observable
public final class LocalAuditLogModel {
    public private(set) var events: [LocalAuditEvent] = []
    public private(set) var didLoad = false
    public private(set) var loadError: String?

    private let runtime: LocalRuntimeBridge

    public init(runtime: LocalRuntimeBridge) {
        self.runtime = runtime
    }

    /// True once a read succeeded and found nothing.
    public var isEmptyAfterLoad: Bool { didLoad && events.isEmpty && loadError == nil }

    public func loadIfNeeded(storageDir: String, sessionId: String) async {
        if !didLoad { await load(storageDir: storageDir, sessionId: sessionId) }
    }

    public func load(storageDir: String, sessionId: String) async {
        do {
            var decoded = try await runtime.readAuditLog(
                storageDir: storageDir, sessionId: sessionId)
            for position in decoded.indices { decoded[position].index = position }
            events = decoded
            loadError = nil
        } catch {
            loadError = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
        didLoad = true
    }
}
#endif
