/// The valid page indexes of a setup flow with `count` pages.
public struct SetupStepRange: Equatable, Sendable {
    public let count: Int

    public init(count: Int) { self.count = count }

    public var last: Int { max(count - 1, 0) }

    /// A stored or requested page, held inside the flow.
    public func clamp(_ step: Int) -> Int { min(max(step, 0), last) }
}
