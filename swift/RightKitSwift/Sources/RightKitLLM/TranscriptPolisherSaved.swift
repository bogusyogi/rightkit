import Foundation

public extension TranscriptPolishMode {
    /// The mode a saved name means. An unknown name is `clean`.
    init(savedName: String) {
        self = TranscriptPolishMode(rawValue: savedName) ?? .clean
    }
}

public extension TranscriptPolisher {
    /// Local cleanup from what is saved: the mode by name, with the user's vocabulary & snippets.
    static func applySaved(_ raw: String, modeName: String, defaults: UserDefaults?) -> String {
        apply(raw, mode: TranscriptPolishMode(savedName: modeName), rules: UserTextRulesStore(defaults: defaults).load())
    }
}
