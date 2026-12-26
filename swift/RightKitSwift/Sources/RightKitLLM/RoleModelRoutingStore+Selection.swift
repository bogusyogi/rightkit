#if !os(watchOS)
extension RoleModelRoutingStore {
    /// The account and model a new chat starts with: the current choice, else the orchestrator, else
    /// the first account. The excluded account is never kept, and its model is not carried over.
    public func startingSelection(
        accountID: String?, modelID: String?, accounts: [ProviderAccount], excludedAccountID: String
    ) -> (accountID: String?, modelID: String?) {
        var accountID = accountID
        var modelID = modelID
        if let preferred = orchestrator(), accounts.contains(where: { $0.id == preferred.accountID }) {
            accountID = accountID ?? preferred.accountID
            modelID = modelID ?? preferred.modelID
        } else {
            accountID = accountID ?? accounts.first?.id
        }
        if accountID == excludedAccountID {
            accountID = accounts.first?.id
            modelID = nil
        }
        if modelID == nil {
            let account = accounts.first(where: { $0.id == accountID })
            modelID = account.flatMap { preferredModel(for: $0.id) } ?? account?.model
        }
        return (accountID, modelID)
    }
}
#endif
