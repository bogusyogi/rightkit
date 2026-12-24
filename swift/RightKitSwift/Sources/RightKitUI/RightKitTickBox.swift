/// A tick box beside a notice's buttons. Ticked, a button does its other choice.
public struct RightKitTickBox: Equatable, Sendable {
    public var isTicked: Bool

    public init(isTicked: Bool = false) {
        self.isTicked = isTicked
    }

    public func choice<Choice>(_ plain: Choice, whenTicked: Choice?) -> Choice {
        isTicked ? whenTicked ?? plain : plain
    }

    /// A notice that says something else is a new question, so the box starts over.
    public mutating func follow<Words: Equatable>(_ old: Words, to new: Words, startsTicked: Bool) {
        if old != new { isTicked = startsTicked }
    }
}
