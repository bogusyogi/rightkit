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

    public mutating func clear() {
        input = ""
        didAttempt = false
    }

    public func showsRefusal(isLicensed: Bool) -> Bool { didAttempt && !isLicensed }
}
