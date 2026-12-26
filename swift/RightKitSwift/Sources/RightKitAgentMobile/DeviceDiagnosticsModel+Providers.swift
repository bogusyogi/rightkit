#if !os(watchOS)
import RightKitAgentClient
import RightKitCredentials
import RightKitLLM

extension DeviceDiagnosticsModel {
    /// Runs the device checks; providers are contacted, through the lock gate, only when `checkProviders` is set.
    public func run(
        conversationCount: Int,
        providers: ProviderAccountStore,
        gate: AppLockGate,
        checkProviders: Bool
    ) async {
        let accounts = providers.accounts
        var contact: (@MainActor (String) async throws -> Int)?
        if checkProviders {
            contact = { id in
                guard let account = accounts.first(where: { $0.id == id }) else { return 0 }
                let auth = try await providers.sessionAuthentication(for: account, gate: gate)
                return try await ProviderModelList.fetch(wireProtocol: account.wireProtocol,
                    baseURL: account.baseURL, apiKey: auth.runtimeBootstrapCredential).count
            }
        }
        await run(
            conversationCount: conversationCount,
            providers: accounts.map { .init(id: $0.id, title: $0.label) },
            modelCount: contact)
    }
}
#endif
