// Provider accounts in user defaults, their keys in the Keychain behind device authentication.
// The host names the defaults key, words the unlock prompt and describes `AuthenticationError`.
#if !os(watchOS)
import Foundation
import Observation
import RightKitCredentials
import Security

public enum MobileProviderSessionAuthentication: Sendable {
    case apiKey(String)

    public var runtimeBootstrapCredential: String {
        switch self {
        case let .apiKey(apiKey): return apiKey
        }
    }
}

@MainActor
@Observable
public final class ProviderAccountStore {
    public private(set) var accounts: [ProviderAccount] = []
    public var lastError: String?

    private let defaultsKey: String
    private let unlockReason: (ProviderAccount) -> String
    private let defaults: UserDefaults
    private let secrets: SecretStore

    public enum AuthenticationError: Error, Equatable {
        case wrongAuthMode(ProviderAccount.AuthMode)
        case oauthRequiresRuntimeBridge
    }

    public init(
        defaultsKey: String,
        unlockReason: @escaping (ProviderAccount) -> String,
        defaults: UserDefaults = .standard,
        secrets: SecretStore
    ) {
        self.defaultsKey = defaultsKey
        self.unlockReason = unlockReason
        self.defaults = defaults
        self.secrets = secrets
        load()
    }

    private func load() {
        guard let data = defaults.data(forKey: defaultsKey),
            let decoded = try? JSONDecoder().decode([ProviderAccount].self, from: data)
        else { return }
        accounts = decoded
    }

    private func persist() {
        guard let data = try? JSONEncoder().encode(accounts) else { return }
        defaults.set(data, forKey: defaultsKey)
    }

    public func setOpenCodeService(_ service: OpenCodeService, for account: ProviderAccount) {
        guard account.openCodeService != nil,
              let index = accounts.firstIndex(where: { $0.id == account.id }) else { return }
        accounts[index].baseURL = service.baseURL
        accounts[index].label = service.label
        persist()
    }

    public func save(_ account: ProviderAccount, apiKey: String) throws {
        guard account.authMode == .apiKey else {
            throw AuthenticationError.wrongAuthMode(account.authMode)
        }
        try secrets.store(apiKey, kind: .providerAPIKey, id: account.id)
        if let index = accounts.firstIndex(where: { $0.id == account.id }) {
            accounts[index] = account
        } else {
            accounts.append(account)
        }
        persist()
    }

    /// Keeps the account, with ``lastError`` set, when its key could not be deleted.
    public func remove(_ account: ProviderAccount) {
        do {
            try secrets.remove(kind: .providerAPIKey, id: account.id)
        } catch {
            lastError = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
            return
        }
        accounts.removeAll { $0.id == account.id }
        persist()
    }

    public func apiKey(for account: ProviderAccount, gate: AppLockGate) async throws -> String {
        switch account.authMode {
        case .apiKey:
            break
        case .oauth:
            throw AuthenticationError.oauthRequiresRuntimeBridge
        }
        try await gate.unlockIfNeeded(reason: unlockReason(account))
        guard let secret = try secrets.read(kind: .providerAPIKey, id: account.id) else {
            throw SecretStore.Failure.keychain(errSecItemNotFound)
        }
        return secret
    }

    public func sessionAuthentication(
        for account: ProviderAccount,
        gate: AppLockGate
    ) async throws -> MobileProviderSessionAuthentication {
        switch account.authMode {
        case .apiKey:
            return .apiKey(try await apiKey(for: account, gate: gate))
        case .oauth:
            throw AuthenticationError.oauthRequiresRuntimeBridge
        }
    }

    /// Accounts that sign in with a saved key.
    public var apiKeyAccountCount: Int { accounts.filter { $0.authMode == .apiKey }.count }

    /// The models this account's key reaches, which also proves the connection.
    public func availableModels(for account: ProviderAccount, gate: AppLockGate) async throws -> [String] {
        let authentication = try await sessionAuthentication(for: account, gate: gate)
        return try await ProviderModelList.fetch(
            wireProtocol: account.wireProtocol,
            baseURL: account.baseURL,
            apiKey: authentication.runtimeBootstrapCredential)
    }
}
#endif
