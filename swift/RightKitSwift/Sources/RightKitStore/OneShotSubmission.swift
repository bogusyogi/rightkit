/// Lets one answer through: a second tap while the first is on its way does nothing.
public struct OneShotSubmission: Equatable, Sendable {
    public private(set) var isSubmitting = false

    public init() {}

    /// True for the first call only.
    public mutating func claim() -> Bool {
        guard !isSubmitting else { return false }
        isSubmitting = true
        return true
    }
}
