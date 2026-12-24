import RightKitLicense

extension ProSessionCoordinator {
    /// Activates the typed token: the field empties only once this device holds claims from it.
    public func activate(_ entry: inout LicenseTokenEntry) {
        entry.activate(set: { setToken($0) }, claims: { claims })
    }
}
