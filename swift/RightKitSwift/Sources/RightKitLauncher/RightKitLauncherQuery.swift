#if os(macOS)
import AppKit
import Foundation

/// How typed launcher text is read. The words that trigger something come from the host.
public enum RightKitLauncherQuery {
    public enum OpenTarget: Equatable, Sendable {
        case url(URL)
        case path(URL, isDirectory: Bool)
    }

    /// The text after one of `prefixes`, "" for a bare prefix, nil when `text` starts with none.
    public static func rest(of text: String, after prefixes: [String]) -> String? {
        let lower = text.lowercased()
        for prefix in prefixes {
            if lower == prefix { return "" }
            if lower.hasPrefix(prefix + " ") {
                return String(text.dropFirst(prefix.count + 1)).trimmingCharacters(in: .whitespaces)
            }
        }
        return nil
    }

    public static func keywordArgument(_ text: String, _ keyword: String) -> String? {
        let key = keyword.trimmingCharacters(in: .whitespaces).lowercased()
        guard !key.isEmpty else { return nil }
        let parts = text.split(separator: " ", maxSplits: 1, omittingEmptySubsequences: true)
        guard let first = parts.first, first.lowercased() == key else { return nil }
        return parts.count > 1 ? parts[1].trimmingCharacters(in: .whitespaces) : ""
    }

    /// The argument of an entry reached by its keyword, or the whole text when it matches the name.
    public static func argument(_ text: String, keyword: String, name: String) -> String? {
        if let argument = keywordArgument(text, keyword) { return argument }
        guard text.count >= 2, RightKitAppIndex.score(text, name) != nil else { return nil }
        return text
    }

    public static func readsAsQuestion(_ text: String, openers: Set<String>, longAt: Int = 5) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty else { return false }
        if trimmed.hasSuffix("?") { return true }
        let words = trimmed.split(separator: " ", omittingEmptySubsequences: true)
        if words.count >= longAt { return true }
        guard words.count >= 2, let first = words.first else { return false }
        let head = first.lowercased().split(whereSeparator: { $0 == "'" || $0 == "\u{2019}" }).first.map(String.init) ?? ""
        return openers.contains(head)
    }

    /// One or two plain words, the shape worth looking up.
    public static func isShortTerm(_ text: String) -> Bool {
        text.count >= 3 && text.split(separator: " ").count <= 2
            && text.allSatisfy { $0.isLetter || $0 == " " || $0 == "-" || $0 == "'" }
    }

    /// A typed web address, or a typed path that exists.
    public static func openTarget(_ text: String) -> OpenTarget? {
        let lower = text.lowercased()
        if lower.hasPrefix("http://") || lower.hasPrefix("https://"),
           let url = URL(string: text), url.host?.isEmpty == false {
            return .url(url)
        }
        guard text.hasPrefix("/") || text.hasPrefix("~") else { return nil }
        let path = (text as NSString).expandingTildeInPath
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory) else { return nil }
        return .path(URL(fileURLWithPath: path), isDirectory: isDirectory.boolValue)
    }

    /// The items whose name `text` matches, or all of them when it matches one of the words for the lot.
    public static func named<Item>(_ text: String, in items: [Item], name: (Item) -> String,
                                   allOn words: [String]) -> (items: [Item], isAll: Bool) {
        let isAll = words.contains { RightKitAppIndex.score(text, $0) != nil }
        return (isAll ? items : items.filter { RightKitAppIndex.score(text, name($0)) != nil }, isAll)
    }

    /// The best `limit` items by their best-scoring key; items no key matches are left out.
    public static func ranked<Item>(_ text: String, _ items: [Item], limit: Int,
                                    keys: (Item) -> [String]) -> [Item] {
        items
            .compactMap { item -> (Item, Int)? in
                keys(item).compactMap { RightKitAppIndex.score(text, $0) }.max().map { (item, $0) }
            }
            .sorted { $0.1 > $1.1 }
            .prefix(limit)
            .map(\.0)
    }
}

extension RightKitAppIndex {
    /// Whether an app's name starts with what was typed, with or without its spaces.
    public func hasExactOrPrefix(_ text: String) -> Bool {
        let query = Array(text.lowercased().filter { !$0.isWhitespace })
        guard !query.isEmpty else { return false }
        let spaced = Array(text.lowercased())
        return apps.contains { app in
            app.lowered.starts(with: spaced) || app.lowered.filter({ !$0.isWhitespace }).starts(with: query)
        }
    }
}

/// A slow per-word lookup, run off the main actor once per word and remembered.
@MainActor
public final class RightKitLookupCache {
    private let lookup: @Sendable (String) -> String?
    private var found: [String: String] = [:]
    private var pending: Set<String> = []
    public var onFound: (() -> Void)?

    public init(lookup: @escaping @Sendable (String) -> String?) {
        self.lookup = lookup
    }

    /// Nil while the lookup runs, "" when there is nothing.
    public func value(for word: String) -> String? {
        let key = word.lowercased()
        if let hit = found[key] { return hit }
        if pending.insert(key).inserted {
            let lookup = self.lookup
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                let value = lookup(word) ?? ""
                DispatchQueue.main.async { [weak self] in
                    MainActor.assumeIsolated {
                        guard let self else { return }
                        self.pending.remove(key)
                        self.found[key] = value
                        self.onFound?()
                    }
                }
            }
        }
        return nil
    }
}

/// The general pasteboard's text, read again only after the pasteboard changes.
@MainActor
public final class RightKitPasteboardTextCache {
    private var cached: (count: Int, text: String)?

    public init() {}

    public func text() -> String {
        let count = NSPasteboard.general.changeCount
        if let cached, cached.count == count { return cached.text }
        let text = RightKitLauncherTemplate.clipboardText()
        cached = (count, text)
        return text
    }
}

/// The running apps, listed once until an app launches or quits.
@MainActor
public final class RightKitRunningAppsCache {
    private var listed: [NSRunningApplication]?
    private var mapped: [String: NSRunningApplication]?
    private var observers: [NSObjectProtocol] = []

    public init() {
        let center = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.didLaunchApplicationNotification, NSWorkspace.didTerminateApplicationNotification] {
            observers.append(center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.forget() }
            })
        }
    }

    public var apps: [NSRunningApplication] {
        if let listed { return listed }
        let found = RightKitRunningApps.running()
        listed = found
        return found
    }

    public var byPath: [String: NSRunningApplication] {
        if let mapped { return mapped }
        var map: [String: NSRunningApplication] = [:]
        for app in apps {
            if let path = app.bundleURL?.path { map[path] = app }
        }
        mapped = map
        return map
    }

    public func forget() {
        listed = nil
        mapped = nil
    }

    /// Asks `app` to quit and lists again once it has had time to go.
    public func quit(_ app: NSRunningApplication, settle: TimeInterval = 0.6,
                     then done: @escaping @MainActor @Sendable () -> Void) {
        app.terminate()
        DispatchQueue.main.asyncAfter(deadline: .now() + settle) { [weak self] in
            MainActor.assumeIsolated {
                self?.forget()
                done()
            }
        }
    }
}

/// File hits for the typed text: narrowed at once on a new keystroke, replaced when the search answers.
public struct RightKitFileResults {
    public private(set) var hits: [RightKitFileSearch.Hit] = []
    public private(set) var cut: RightKitFileSearch.Cut?

    public init() {}

    public mutating func narrow(to text: String) {
        let lowered = text.lowercased()
        hits = hits.filter { $0.url.lastPathComponent.lowercased().contains(lowered) }
    }

    public mutating func clear() {
        hits = []
        cut = nil
    }

    /// False when the answer changes nothing.
    public mutating func accept(_ hits: [RightKitFileSearch.Hit], cut: RightKitFileSearch.Cut?) -> Bool {
        guard hits != self.hits || cut != self.cut else { return false }
        self.hits = hits
        self.cut = cut
        return true
    }
}
#endif
