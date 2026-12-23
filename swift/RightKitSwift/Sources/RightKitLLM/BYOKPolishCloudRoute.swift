import Foundation

public extension TranscriptPolishRun.Selection.Cloud {
    /// The route that sends text with the user's stored key, or nil when no key is stored.
    /// A key that may be stored but cannot be read still gives the route, and sending fails with `unreadable`,
    /// so the user is told instead of silently getting local cleanup.
    @MainActor
    static func keyed(
        providerID: String,
        providerName: String,
        keys: BYOKPolishKeyStore,
        unreadable: any Error,
        send: @escaping @MainActor (_ key: String) async throws -> String
    ) -> TranscriptPolishRun.Selection.Cloud? {
        let stored = keys.key(for: providerID).flatMap { $0.isEmpty ? nil : $0 }
        guard stored != nil || keys.keyState(for: providerID) == .unreadable else { return nil }
        return .init(
            providerID: providerID,
            providerName: providerName,
            hasConsent: { keys.hasCloudConsent(for: providerID) },
            send: {
                guard let stored else { throw unreadable }
                return try await send(stored)
            }
        )
    }
}
