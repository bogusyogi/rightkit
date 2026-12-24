#if canImport(Combine)
import Combine
import Foundation

/// Observable editing state. App supplies provider IDs, display wording & credential handles.
@MainActor
public final class BYOKPolishSettings: ObservableObject {
    @Published public private(set) var savedProviders: Set<String> = []
    /// A key may be stored for these, but the Keychain could not be read.
    @Published public private(set) var unreadableProviders: Set<String> = []
    @Published public private(set) var selectedProvider: String
    @Published public var lastMessage = ""

    public enum Outcome { case saved, cleared, failed(Error), clearFailed(Error) }
    private let store: BYOKPolishKeyStore
    private let message: (String, Outcome) -> String

    public init(store: BYOKPolishKeyStore, validProviderIDs: [String], message: @escaping (String, Outcome) -> String) {
        self.store = store
        self.message = message
        store.migrateLegacyKeysIfNeeded()
        self.selectedProvider = store.selectedProvider(validProviderIDs: validProviderIDs)
        reload()
    }

    public func reload() {
        let states = store.providerIDs.map { ($0, store.keyState(for: $0)) }
        savedProviders = Set(states.filter { $0.1 == .saved }.map(\.0))
        unreadableProviders = Set(states.filter { $0.1 == .unreadable }.map(\.0))
    }
    /// A blank entry has nothing to save.
    public nonisolated static func canSave(_ key: String) -> Bool {
        !key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    public func save(_ key: String, for provider: String) {
        let trimmed = key.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            try store.save(trimmed, for: provider)
            reload()
            lastMessage = message(provider, .saved)
        } catch {
            reload()
            lastMessage = message(provider, trimmed.isEmpty ? .clearFailed(error) : .failed(error))
        }
    }
    public func clear(_ provider: String) {
        do {
            try store.deleteKey(for: provider)
            reload()
            lastMessage = message(provider, .cleared)
        } catch {
            reload()
            lastMessage = message(provider, .clearFailed(error))
        }
    }
    public func select(_ provider: String) {
        selectedProvider = provider
        store.saveSelectedProvider(provider)
    }
}
#endif
