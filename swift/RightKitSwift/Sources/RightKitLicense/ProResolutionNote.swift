extension ProEntitlementResolver.ProResolutionState {
    /// The one line under a plan: the store's error, else its message, else why the licence is free.
    public func note(
        storeError: String?, storeMessage: String, failure text: (ContinuityBridgeFailure) -> String?
    ) -> String? {
        if let storeError, !storeError.isEmpty { return storeError }
        if !storeMessage.isEmpty { return storeMessage }
        if case let .free(failure) = self, let failure { return text(failure) }
        return nil
    }
}
