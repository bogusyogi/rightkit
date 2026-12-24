#if canImport(LocalAuthentication) && canImport(Observation)
import RightKitCredentials

extension DeviceAppLock {
    /// Turns the lock on at once, and off only after the owner confirms with `reason`.
    public func setEnabled(_ on: Bool, confirmingOff reason: String) {
        if on {
            setEnabled(true)
        } else {
            Task { if await confirmOwner(reason: reason) { setEnabled(false) } }
        }
    }
}
#endif
