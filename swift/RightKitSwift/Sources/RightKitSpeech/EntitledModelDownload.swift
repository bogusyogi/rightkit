#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
import Foundation

public extension ModelDownloadAuthorization {
    /// Models whose backend starts with `freeBackendPrefix` use a worker grant. Every other model is
    /// paid: the entitlement is read only for those, and ``entitledBearer(token:isEntitled:otherwise:)`` decides.
    static func grantOrEntitledBearer(
        backend: String,
        freeBackendPrefix: String,
        entitlement: @Sendable () async -> (token: String?, isEntitled: Bool),
        otherwise failure: @autoclosure () -> any Error
    ) async throws -> ModelDownloadAuthorization {
        if backend.hasPrefix(freeBackendPrefix) { return .workerGrant }
        let stored = await entitlement()
        return try entitledBearer(token: stored.token, isEntitled: stored.isEntitled, otherwise: failure())
    }
}
#endif
