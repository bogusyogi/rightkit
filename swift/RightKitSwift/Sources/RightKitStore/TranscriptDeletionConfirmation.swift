/// The way a removal the user asks for reaches the history: it waits here, and nothing is removed until
/// the user confirms it.
public struct TranscriptDeletionConfirmation: Equatable, Sendable {
    /// What the confirmation asks about; nil while nothing is asked.
    public private(set) var pending: TranscriptDeletionRequest?

    public init() {}

    public var isPending: Bool { pending != nil }

    public mutating func ask(_ request: TranscriptDeletionRequest) {
        pending = request
    }

    public mutating func cancel() {
        pending = nil
    }

    /// The user agreed to `request`, the one the confirmation showed. It is passed in because a dialog
    /// may dismiss itself, and so cancel, before its button's action runs.
    public mutating func confirm(
        _ request: TranscriptDeletionRequest, perform: (TranscriptDeletionRequest) -> Void
    ) {
        pending = nil
        perform(request)
    }
}
