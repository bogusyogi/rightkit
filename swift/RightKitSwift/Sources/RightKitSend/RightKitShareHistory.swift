#if os(macOS)
import Foundation

/// The last thing received by way of the clipboard.
public struct RightKitShareLast: Codable, Equatable, Sendable {
    public var kind: String
    public var text: String?
    public var files: [String]?
    public var at: Double

    public init(kind: String, text: String?, files: [String]?, at: Double) {
        self.kind = kind
        self.text = text
        self.files = files
        self.at = at
    }
}

public struct RightKitShareShelfEntry: Codable, Equatable, Sendable {
    public var path: String
    public var from: String
    public var at: Double
    public var text: String?

    public init(path: String, from: String, at: Double, text: String?) {
        self.path = path
        self.from = from
        self.at = at
        self.text = text
    }
}

extension RightKitShareShelfEntry {
    /// The size of a received file as it stands on disk, nil when it cannot be read.
    public static func byteCount(atPath path: String) -> Int? {
        (try? URL(fileURLWithPath: path).resourceValues(forKeys: [.fileSizeKey]))?.fileSize
    }
}

/// A received file or piece of text still to hand.
public struct RightKitShareTile: Identifiable, Equatable, Sendable {
    public let id: String
    public let path: String?
    public let text: String?
}

/// What was received, kept in two JSON files the host names.
@MainActor
public final class RightKitShareHistory {
    public let textCap: Int
    public let tileCap: Int
    private let lastURL: URL
    private let shelfURL: URL
    private let truncatedMark: String
    public private(set) var last: RightKitShareLast?
    public private(set) var entries: [RightKitShareShelfEntry] = []

    public init(lastURL: URL, shelfURL: URL, textCap: Int, tileCap: Int, truncatedMark: String) {
        self.lastURL = lastURL
        self.shelfURL = shelfURL
        self.textCap = textCap
        self.tileCap = tileCap
        self.truncatedMark = truncatedMark
    }

    public func load() {
        last = (try? Data(contentsOf: lastURL)).flatMap { try? JSONDecoder().decode(RightKitShareLast.self, from: $0) }
        entries = loadShelf()
    }

    private func loadShelf() -> [RightKitShareShelfEntry] {
        guard let data = try? Data(contentsOf: shelfURL) else { return [] }
        if let entries = try? JSONDecoder().decode([RightKitShareShelfEntry].self, from: data) { return entries }
        let paths = (try? JSONDecoder().decode([String].self, from: data)) ?? []
        return paths.map { RightKitShareShelfEntry(path: $0, from: "", at: 0, text: nil) }
    }

    public func capped(_ text: String) -> String {
        guard text.utf8.count > textCap else { return text }
        var kept = String.UnicodeScalarView()
        var bytes = 0
        for scalar in text.unicodeScalars {
            bytes += String(scalar).utf8.count
            if bytes > textCap { break }
            kept.append(scalar)
        }
        return String(kept) + truncatedMark
    }

    public func rememberLast(_ item: RightKitShareLast) {
        last = item
        write(item, to: lastURL)
    }

    public func rememberShelf(files: [String], from peer: String) {
        let now = Date().timeIntervalSince1970
        insert(files.map { RightKitShareShelfEntry(path: $0, from: peer, at: now, text: nil) })
    }

    public func rememberShelf(text: String, from peer: String) {
        let clean = capped(text)
        guard !clean.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        insert([RightKitShareShelfEntry(path: "", from: peer, at: Date().timeIntervalSince1970, text: clean)])
    }

    /// Keeps received text as the last thing and on the shelf.
    func remember(text: String, from peer: String) {
        rememberLast(RightKitShareLast(kind: "text", text: capped(text), files: nil, at: Date().timeIntervalSince1970))
        rememberShelf(text: text, from: peer)
    }

    /// Keeps received files as the last thing and on the shelf; no files change nothing.
    func remember(files: [String], from peer: String) {
        guard !files.isEmpty else { return }
        rememberLast(RightKitShareLast(kind: "files", text: nil, files: files, at: Date().timeIntervalSince1970))
        rememberShelf(files: files, from: peer)
    }

    private func insert(_ fresh: [RightKitShareShelfEntry]) {
        var seen = Set<String>()
        entries = Array((fresh + entries)
            .filter { seen.insert($0.text.map { "text:" + $0 } ?? $0.path).inserted }
            .prefix(tileCap))
        write(entries, to: shelfURL)
    }

    private func write<Value: Encodable>(_ value: Value, to url: URL) {
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        if let data = try? JSONEncoder().encode(value) {
            try? data.write(to: url, options: .atomic)
        }
    }

    public func tiles() -> [RightKitShareTile] {
        Array(entries.compactMap { entry -> RightKitShareTile? in
            if let text = entry.text {
                return RightKitShareTile(id: "text:\(Int(entry.at)):\(text.hashValue)", path: nil, text: text)
            }
            guard FileManager.default.fileExists(atPath: entry.path) else { return nil }
            return RightKitShareTile(id: entry.path, path: entry.path, text: nil)
        }
        .prefix(tileCap))
    }
}
#endif
