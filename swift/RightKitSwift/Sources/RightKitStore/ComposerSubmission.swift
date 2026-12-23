import Foundation
import Observation

public enum ComposerSendResult: Sendable, Equatable {
    case sent
    case failed(message: String)
}

public enum ComposerSubmission {
    public static func trimmedText(_ text: String) -> String {
        text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public static func canSend(_ text: String, isBusy: Bool = false) -> Bool {
        !isBusy && !trimmedText(text).isEmpty
    }

    /// The draft with `text` added at its end, separated by a space unless the draft already ends in white space.
    public static func appending(_ text: String, to draft: String) -> String {
        if draft.isEmpty { return text }
        if draft.hasSuffix(" ") || draft.hasSuffix("\n") { return draft + text }
        return draft + " " + text
    }

    /// What to send for a draft: trimmed, then replaced by `expand` when it knows the text. Nil when empty.
    @MainActor
    public static func outgoingText(_ draft: String, expand: (@MainActor (String) -> String?)? = nil) -> String? {
        let text = trimmedText(draft)
        guard !text.isEmpty else { return nil }
        return expand?(text) ?? text
    }
}

/// Carries text another view wants appended to a composer's draft.
@MainActor
@Observable
public final class ComposerInsertionRelay {
    public var pendingInsertion: String?

    public init() {}

    public func insert(_ text: String) {
        pendingInsertion = text
    }
}
