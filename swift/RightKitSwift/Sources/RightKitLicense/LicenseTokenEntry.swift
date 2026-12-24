/// A licence token pasted into a field: activation empties it on success and reports a refusal otherwise.
public struct LicenseTokenEntry: Equatable, Sendable {
    public var input = ""
    private var didAttempt = false

    public init() {}

    /// `apply` hands the token to the licence store and returns whether it is now licensed.
    public mutating func activate(_ apply: (String) -> Bool) {
        didAttempt = true
        if apply(input) { input = "" }
    }

    /// Hands the token to the licence store, then asks the store whether it now holds claims.
    public mutating func activate<Claims>(set: (String) -> Void, claims: () -> Claims?) {
        activate {
            set($0)
            return claims() != nil
        }
    }

    public mutating func clear() {
        input = ""
        didAttempt = false
    }

    public func showsRefusal(isLicensed: Bool) -> Bool { didAttempt && !isLicensed }
}
