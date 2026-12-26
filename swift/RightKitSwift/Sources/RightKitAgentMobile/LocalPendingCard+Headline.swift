#if !os(watchOS)
extension LocalPendingCard {
    /// A question card's first header, or else its first question; nil for a plan or an empty card.
    public var headline: String? {
        guard case .question(let pending) = self, let first = pending.questions.first else { return nil }
        if let header = first.header, !header.isEmpty { return header }
        return first.question
    }
}
#endif
