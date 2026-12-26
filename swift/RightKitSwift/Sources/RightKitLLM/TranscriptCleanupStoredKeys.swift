import Foundation

public extension TranscriptCleanupPipeline.Request {
    /// The request of a host whose cloud providers use the user's stored keys. The saved provider is
    /// read now; its raw value is the provider id. `onDeviceID` is nil for a provider that is not the
    /// on-device model, and `cloud` is nil for a choice that keeps the text on the device.
    @MainActor
    static func storedKeys<Provider: RawRepresentable & CaseIterable & Sendable>(
        advancedCleanup: Bool,
        aiEnabled: Bool,
        keys: BYOKPolishKeyStore,
        fallback: Provider,
        unreadable: any Error,
        isEntitled: @escaping @MainActor () async -> Bool,
        onDeviceID: @escaping @MainActor (Provider) -> String?,
        onDevice: @escaping @MainActor (_ source: String, _ mode: TranscriptRewriteMode) async throws -> String,
        cloud: @escaping @MainActor (Provider) -> (
            name: String,
            send: @MainActor (_ key: String, _ source: String, _ mode: TranscriptRewriteMode) async throws -> String
        )?
    ) -> TranscriptCleanupPipeline.Request where Provider.RawValue == String {
        let provider = keys.selectedProvider(fallback: fallback)
        return .init(
            advancedCleanup: advancedCleanup,
            aiEnabled: aiEnabled,
            isEntitled: isEntitled,
            select: { source, mode in
                .choose(
                    onDeviceID: onDeviceID(provider),
                    onDevice: { try await onDevice(source, mode) },
                    cloud: {
                        guard let route = cloud(provider) else { return nil }
                        return .keyed(
                            providerID: provider.rawValue,
                            providerName: route.name,
                            keys: keys,
                            unreadable: unreadable,
                            send: { try await route.send($0, source, mode) }
                        )
                    }
                )
            },
            saveOutcome: { keys.saveLastPolishOutcome($0) }
        )
    }
}
