import Foundation

/// What one line of a unified diff is.
public enum DiffLineKind: Equatable, Sendable {
    case addition, removal, hunk, meta, context

    public init(of line: String) {
        if line.hasPrefix("+++") || line.hasPrefix("---") {
            self = .meta
        } else if line.hasPrefix("@@") {
            self = .hunk
        } else if line.hasPrefix("+") {
            self = .addition
        } else if line.hasPrefix("-") {
            self = .removal
        } else {
            self = .context
        }
    }
}

public struct DiffLine: Equatable, Sendable {
    public let text: String
    public let kind: DiffLineKind

    public init(text: String, kind: DiffLineKind) {
        self.text = text
        self.kind = kind
    }

    public static func lines(in diff: String) -> [DiffLine] {
        diff.components(separatedBy: "\n").map { DiffLine(text: $0, kind: DiffLineKind(of: $0)) }
    }
}
