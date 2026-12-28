import Foundation

/// The texts one launcher opening offers to search by meaning, already written as `launcher.related` takes
/// them, so that each query only adds itself. A private clip is not in them at all.
struct RightKitLauncherRelatedTexts: Sendable {
    static let noteCharacters = 8192

    struct Clip: Sendable {
        let key: String
        let body: String
        let isPrivate: Bool
    }

    private struct Text: Encodable {
        let key: String
        let kind: String
        let body: String
    }

    private struct Question: Encodable {
        let query: String
        let names: [String]
    }

    private let texts: Data

    init(notes: [(id: String, text: String)], snippets: [(name: String, body: String)], clips: [Clip]) {
        var all = notes.map {
            Text(key: "note:\($0.id)", kind: "note", body: String($0.text.prefix(Self.noteCharacters)))
        }
        all += snippets.enumerated().map {
            Text(key: "snippet:\($0.offset)", kind: "snippet", body: $0.element.name + "\n" + $0.element.body)
        }
        all += clips.filter { !$0.isPrivate }.map { Text(key: $0.key, kind: "clipboard", body: $0.body) }
        texts = (try? JSONEncoder().encode(all)) ?? Data("[]".utf8)
    }

    /// Whether to search by meaning at all: for a long query, or when no name holds the typed words. The same
    /// rule as `eligible` in rightkit-launcher.
    static func eligible(query: String, names: [String]) -> Bool {
        let words = query.split(whereSeparator: \.isWhitespace).map { $0.lowercased() }
        guard !words.isEmpty else { return false }
        let wanted = words.joined(separator: " ")
        return words.count >= 3 || !names.contains { $0.lowercased().contains(wanted) }
    }

    /// `{query, names, texts}`.
    func params(query: String, names: [String]) -> Data? {
        guard var out = try? JSONEncoder().encode(Question(query: query, names: names)),
              out.popLast() == UInt8(ascii: "}") else { return nil }
        out.append(contentsOf: Array(#","texts":"#.utf8))
        out.append(texts)
        out.append(UInt8(ascii: "}"))
        return out
    }
}
