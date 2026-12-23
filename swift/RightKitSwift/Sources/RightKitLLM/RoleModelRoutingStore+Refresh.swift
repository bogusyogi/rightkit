// Sits beside the store, which watchOS does not build.
#if !os(watchOS)
import Foundation
import RightKitCredentials

public enum ProviderCatalogRefreshFailure: Error, Equatable {
    case accountRemoved
    case unsupported(ProviderAccount.AuthMode)
}

extension RoleModelRoutingStore {
    /// Pulls the provider's model list and stores it. `started` runs once the account is known to be usable.
    public func refreshCatalog(
        accountID: String,
        providers: ProviderAccountStore,
        gate: AppLockGate,
        started: @MainActor () -> Void
    ) async throws {
        guard let latest = providers.accounts.first(where: { $0.id == accountID }) else {
            throw ProviderCatalogRefreshFailure.accountRemoved
        }
        guard latest.authMode == .apiKey else {
            throw ProviderCatalogRefreshFailure.unsupported(latest.authMode)
        }
        started()
        let authentication = try await providers.sessionAuthentication(for: latest, gate: gate)
        let models = try await ProviderModelList.fetch(
            wireProtocol: latest.wireProtocol,
            baseURL: latest.baseURL,
            apiKey: authentication.runtimeBootstrapCredential
        )
        setCatalog(models, for: latest.id)
    }
}
#endif
