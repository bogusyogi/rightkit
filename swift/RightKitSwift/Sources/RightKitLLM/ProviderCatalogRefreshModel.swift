// The model inventory rules of a provider: what is loaded, when it refreshes and what a refusal says.
#if !os(watchOS)
import Foundation
import Observation
import RightKitCredentials

/// The host's words for a refused refresh.
public struct ProviderCatalogRefreshMessages: Sendable {
    public var accountRemoved: String
    public var unsupported: @Sendable (ProviderAccount.AuthMode) -> String

    public init(
        accountRemoved: String, unsupported: @escaping @Sendable (ProviderAccount.AuthMode) -> String
    ) {
        self.accountRemoved = accountRemoved
        self.unsupported = unsupported
    }
}

@MainActor
@Observable
public final class ProviderCatalogRefreshModel {
    public private(set) var isRefreshing = false
    public private(set) var errorMessage: String?

    @ObservationIgnored private let messages: ProviderCatalogRefreshMessages

    public init(messages: ProviderCatalogRefreshMessages) {
        self.messages = messages
    }

    public func refreshIfEmpty<Role: Hashable & Codable & Sendable>(
        accountID: String, routing: RoleModelRoutingStore<Role>,
        providers: ProviderAccountStore, gate: AppLockGate
    ) async {
        guard routing.catalog(for: accountID).isEmpty else { return }
        await refresh(accountID: accountID, routing: routing, providers: providers, gate: gate)
    }

    public func refresh<Role: Hashable & Codable & Sendable>(
        accountID: String, routing: RoleModelRoutingStore<Role>,
        providers: ProviderAccountStore, gate: AppLockGate
    ) async {
        defer { isRefreshing = false }
        do {
            try await routing.refreshCatalog(accountID: accountID, providers: providers, gate: gate) {
                isRefreshing = true
                errorMessage = nil
            }
        } catch ProviderCatalogRefreshFailure.accountRemoved {
            errorMessage = messages.accountRemoved
        } catch ProviderCatalogRefreshFailure.unsupported(let mode) {
            errorMessage = messages.unsupported(mode)
        } catch {
            errorMessage = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
    }
}

extension RoleModelRoutingStore {
    /// How many of the provider's models are enabled; nil until its list has been loaded.
    public func inventory(for accountID: String) -> (enabled: Int, total: Int)? {
        let total = catalog(for: accountID).count
        guard total > 0 else { return nil }
        return (enabledModels(for: accountID).count, total)
    }
}

extension ProviderAccountStore {
    /// The account's label, or the host's words for an account that is gone.
    public func label(forAccountID id: String, removed: String) -> String {
        accounts.first { $0.id == id }?.label ?? removed
    }
}

extension ProviderCatalogRefreshModel {
    /// Nothing is listed and nothing is on the way.
    public func showsEmptyState(models: [String]) -> Bool { models.isEmpty && !isRefreshing }
}
#endif
