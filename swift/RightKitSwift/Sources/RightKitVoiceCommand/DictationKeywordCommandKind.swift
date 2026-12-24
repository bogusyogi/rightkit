/// The text a host's keyword spotter reports for each spoken command. Telemetry records it too.
public protocol DictationKeywordLabels {
    static func label(for command: DictationSpokenCommandKind) -> String
}

/// A command kind that says which spoken command it is.
public protocol DictationSpokenCommandClassifying {
    var spokenKind: DictationSpokenCommandKind { get }
}

/// A keyword spotter's command kind: the shared spoken commands under the host's labels.
public struct DictationKeywordCommandKind<Labels: DictationKeywordLabels>:
    RawRepresentable, Equatable, Sendable, CaseIterable, DictationSpokenCommandClassifying
{
    public let spokenKind: DictationSpokenCommandKind

    public init(_ spokenKind: DictationSpokenCommandKind) {
        self.spokenKind = spokenKind
    }

    /// Nil for a label that names none of the commands.
    public init?(rawValue: String) {
        guard let match = DictationSpokenCommandKind.allCases.first(where: { Labels.label(for: $0) == rawValue })
        else { return nil }
        spokenKind = match
    }

    public var rawValue: String { Labels.label(for: spokenKind) }

    public static var allCases: [Self] { DictationSpokenCommandKind.allCases.map { Self($0) } }
}
