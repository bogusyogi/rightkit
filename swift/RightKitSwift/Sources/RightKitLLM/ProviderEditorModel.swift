// SecretStore and AppLockGate need LocalAuthentication, which watchOS does not have.
#if !os(watchOS)
import Foundation
import Observation
import RightKitCredentials

/// Adding or editing one API-key provider: preset defaults, validation, connection check and save.
@MainActor
@Observable
public final class ProviderEditorModel {
    public struct Saved: Sendable {
        public let accountID: String
        public let catalog: [String]
        /// Set when an edit moved the account to another endpoint or protocol.
        public let replacedAccountID: String?
    }

    public let account: ProviderAccount?
    public var preset: ProviderPreset = .anthropic
    public var wireProtocol: ProviderAccount.WireProtocol = .anthropic
    public var label = ProviderPreset.anthropic.label
    public var baseURL = ProviderPreset.anthropic.baseURL
    public var model = ProviderPreset.anthropic.model
    public var apiKey = ""
    public private(set) var checking = false
    public private(set) var error: String?

    @ObservationIgnored private let emptyCatalogMessage: String

    public init(account: ProviderAccount? = nil, emptyCatalogMessage: String) {
        self.account = account
        self.emptyCatalogMessage = emptyCatalogMessage
        if let account {
            preset = ProviderPreset.allCases.first { $0.baseURL == account.baseURL } ?? .custom
            wireProtocol = account.wireProtocol
            label = account.label
            baseURL = account.baseURL
            model = account.model
        }
    }

    /// Fills the fields a picked preset owns, keeping anything the user typed.
    public func apply(_ new: ProviderPreset) {
        if label.isEmpty || ProviderPreset.allCases.contains(where: { $0.label == label }) {
            label = new.label
        }
        wireProtocol = new.wireProtocol
        if new != .custom || ProviderPreset.allCases.contains(where: { $0.baseURL == baseURL }) {
            baseURL = new.baseURL
        }
        if model.isEmpty || ProviderPreset.allCases.contains(where: { $0.model == model }) {
            model = new.model
        }
    }

    public var isValid: Bool {
        guard let url = URL(string: baseURL.trimmingCharacters(in: .whitespacesAndNewlines)),
              url.scheme == "https", let host = url.host, !host.isEmpty,
              url.user == nil, url.password == nil else { return false }
        return !label.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (account != nil || !apiKey.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
    }

    public var canSave: Bool { isValid && !checking }

    public func save(providers: ProviderAccountStore, gate: AppLockGate) async -> Saved? {
        guard canSave else { return nil }
        checking = true
        error = nil
        defer { checking = false }
        do {
            let replacement = apiKey.trimmingCharacters(in: .whitespacesAndNewlines)
            let key: String
            if replacement.isEmpty, let account {
                guard account.authMode == .apiKey else { return nil }
                key = try await providers.sessionAuthentication(for: account, gate: gate).runtimeBootstrapCredential
            } else { key = replacement }
            let endpoint = baseURL.trimmingCharacters(in: .whitespacesAndNewlines)
            let catalog = try await ProviderModelList.fetch(wireProtocol: wireProtocol, baseURL: endpoint, apiKey: key)
            guard !catalog.isEmpty else {
                error = emptyCatalogMessage
                return nil
            }
            let requested = model.trimmingCharacters(in: .whitespacesAndNewlines)
            let saved = ProviderAccount(
                id: account?.id ?? UUID().uuidString,
                label: label.trimmingCharacters(in: .whitespacesAndNewlines),
                wireProtocol: wireProtocol, baseURL: endpoint,
                model: catalog.contains(requested) ? requested : catalog[0]
            )
            try providers.save(saved, apiKey: key)
            var replaced: String?
            if let account, account.baseURL != endpoint || account.wireProtocol != wireProtocol {
                replaced = account.id
            }
            return Saved(accountID: saved.id, catalog: catalog, replacedAccountID: replaced)
        } catch {
            self.error = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
            return nil
        }
    }
}
#endif
