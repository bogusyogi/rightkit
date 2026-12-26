// Which models each account shows, which one orchestrates and which one each host-defined role uses.
// The host names the roles and the defaults key.
#if !os(watchOS)
import Foundation
import Observation

public struct ModelReference: Codable, Hashable, Identifiable, Sendable {
    public let accountID: String
    public let modelID: String

    public var id: String { "\(accountID)::\(modelID)" }

    public init(accountID: String, modelID: String) {
        self.accountID = accountID
        self.modelID = modelID
    }
}

@MainActor
@Observable
public final class RoleModelRoutingStore<Role: Hashable & Codable & Sendable> {
    private struct Payload: Codable {
        var catalogs: [String: [String]] = [:]
        var refreshedAt: [String: Date] = [:]
        var visibleModels: [String: Set<String>] = [:]
        var orchestrator: ModelReference?
        var roleModels: [Role: ModelReference] = [:]
    }

    private let defaultsKey: String
    private let defaults: UserDefaults
    private var payload = Payload()

    public init(defaultsKey: String, defaults: UserDefaults = .standard) {
        self.defaultsKey = defaultsKey
        self.defaults = defaults
        guard let data = defaults.data(forKey: defaultsKey),
              let decoded = try? JSONDecoder().decode(Payload.self, from: data)
        else { return }
        payload = decoded
    }

    public func catalog(for accountID: String) -> [String] {
        payload.catalogs[accountID] ?? []
    }

    public func refreshedAt(for accountID: String) -> Date? {
        payload.refreshedAt[accountID]
    }

    public func isVisible(_ modelID: String, for accountID: String) -> Bool {
        payload.visibleModels[accountID]?.contains(modelID) ?? false
    }

    public func enabledModels(for accountID: String, constrainedTo modelIDs: [String]? = nil) -> [String] {
        let source = modelIDs ?? catalog(for: accountID)
        let visible = payload.visibleModels[accountID] ?? []
        return source.filter(visible.contains)
    }

    public func setCatalog(_ modelIDs: [String], for accountID: String) {
        let catalog = Array(Set(modelIDs.filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })).sorted()
        let priorVisible = payload.visibleModels[accountID]
        payload.catalogs[accountID] = catalog
        payload.refreshedAt[accountID] = Date()
        payload.visibleModels[accountID] = priorVisible.map { $0.intersection(Set(catalog)) } ?? Set(catalog)
        repairReferences()
        persist()
    }

    public func setVisible(_ visible: Bool, modelID: String, accountID: String) {
        var models = payload.visibleModels[accountID] ?? []
        if visible { models.insert(modelID) } else { models.remove(modelID) }
        payload.visibleModels[accountID] = models
        repairReferences()
        persist()
    }

    /// Makes a picked model the orchestrator, unless there is no account or it is `excluded`.
    /// False when nothing was changed.
    @discardableResult
    public func chooseOrchestrator(accountID: String?, modelID: String, excluding excluded: String) -> Bool {
        guard let accountID, accountID != excluded else { return false }
        setOrchestrator(ModelReference(accountID: accountID, modelID: modelID))
        return true
    }

    public func setOrchestrator(_ reference: ModelReference?) {
        payload.orchestrator = validated(reference)
        persist()
    }

    public func orchestrator() -> ModelReference? { validated(payload.orchestrator) }

    public func model(for role: Role) -> ModelReference? {
        validated(payload.roleModels[role])
    }

    public func setModel(_ reference: ModelReference?, for role: Role) {
        if let validated = validated(reference) {
            payload.roleModels[role] = validated
        } else {
            payload.roleModels.removeValue(forKey: role)
        }
        persist()
    }

    public func availableReferences(accounts: [ProviderAccount]) -> [ModelReference] {
        accounts.flatMap { account in
            enabledModels(for: account.id).map { ModelReference(accountID: account.id, modelID: $0) }
        }
    }

    public func preferredModel(for accountID: String) -> String? {
        guard let choice = orchestrator(), choice.accountID == accountID else { return nil }
        return choice.modelID
    }

    public func removeAccount(_ accountID: String) {
        payload.catalogs.removeValue(forKey: accountID)
        payload.refreshedAt.removeValue(forKey: accountID)
        payload.visibleModels.removeValue(forKey: accountID)
        if payload.orchestrator?.accountID == accountID { payload.orchestrator = nil }
        payload.roleModels = payload.roleModels.filter { $0.value.accountID != accountID }
        persist()
    }

    /// Takes a saved provider edit: forgets the account it replaced and records the new catalog.
    public func apply(_ saved: ProviderEditorModel.Saved) {
        if let replaced = saved.replacedAccountID { removeAccount(replaced) }
        setCatalog(saved.catalog, for: saved.accountID)
    }

    /// Removes the accounts at `offsets` from both routing and the account store.
    public func removeAccounts(at offsets: IndexSet, from providers: ProviderAccountStore) {
        offsets.map { providers.accounts[$0] }.forEach { remove($0, from: providers) }
    }

    /// Removes one account from both routing and the account store, or from neither when its key could not
    /// be deleted.
    public func remove(_ account: ProviderAccount, from providers: ProviderAccountStore) {
        providers.remove(account)
        guard !providers.accounts.contains(where: { $0.id == account.id }) else { return }
        removeAccount(account.id)
    }

    /// Moves an account to another billing route and forgets the models of the route it had.
    public func setOpenCodeService(
        _ service: OpenCodeService, for account: ProviderAccount, in providers: ProviderAccountStore
    ) {
        guard let current = account.openCodeService, current != service else { return }
        removeAccount(account.id)
        providers.setOpenCodeService(service, for: account)
    }

    private func validated(_ reference: ModelReference?) -> ModelReference? {
        guard let reference,
              payload.visibleModels[reference.accountID]?.contains(reference.modelID) == true
        else { return nil }
        return reference
    }

    private func repairReferences() {
        payload.orchestrator = validated(payload.orchestrator)
        payload.roleModels = payload.roleModels.compactMapValues(validated)
    }

    private func persist() {
        guard let data = try? JSONEncoder().encode(payload) else { return }
        defaults.set(data, forKey: defaultsKey)
    }
}
#endif
