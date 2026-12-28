import Foundation

public struct RightKitLauncherAppHotkey: Codable, Equatable, Sendable {
    public var path: String
    public var hotkey: String

    public init(path: String, hotkey: String) {
        self.path = path
        self.hotkey = hotkey
    }
}

public struct RightKitLauncherQuicklink: Codable, Equatable, Sendable {
    public var name: String
    public var keyword: String
    public var template: String

    public init(name: String, keyword: String, template: String) {
        self.name = name
        self.keyword = keyword
        self.template = template
    }
}

public struct RightKitLauncherSnippet: Codable, Equatable, Sendable {
    public var name: String
    public var keyword: String
    public var body: String

    public init(name: String, keyword: String, body: String) {
        self.name = name
        self.keyword = keyword
        self.body = body
    }
}

public struct RightKitLauncherCommand: Codable, Equatable, Sendable {
    public var name: String
    public var keyword: String
    public var command: String
    public var hotkey: String

    public init(name: String, keyword: String, command: String, hotkey: String) {
        self.name = name
        self.keyword = keyword
        self.command = command
        self.hotkey = hotkey
    }
}

public struct RightKitLauncherShortcutAlias: Codable, Equatable, Sendable {
    public var shortcut: String
    public var alias: String

    public init(shortcut: String, alias: String) {
        self.shortcut = shortcut
        self.alias = alias
    }

    public static func isValidAlias(_ alias: String) -> Bool {
        (1...16).contains(alias.count) && alias.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber) }
    }

    public static func usable(_ list: [RightKitLauncherShortcutAlias]) -> [RightKitLauncherShortcutAlias] {
        var seen = Set<String>()
        var out: [RightKitLauncherShortcutAlias] = []
        for entry in list {
            let name = entry.shortcut.trimmingCharacters(in: .whitespaces)
            let alias = entry.alias.trimmingCharacters(in: .whitespaces)
            guard !name.isEmpty, isValidAlias(alias), !seen.contains(alias.lowercased()) else { continue }
            seen.insert(alias.lowercased())
            out.append(RightKitLauncherShortcutAlias(shortcut: name, alias: alias))
        }
        return out
    }
}

public struct RightKitLauncherShortcutHotkey: Codable, Equatable, Sendable {
    public var shortcut: String
    public var hotkey: String

    public init(shortcut: String, hotkey: String) {
        self.shortcut = shortcut
        self.hotkey = hotkey
    }
}

public struct RightKitLauncherConfig: Codable, Equatable, Sendable {
    public var pinnedApps: [String]
    public var fileFolders: [String]
    public var appHotkeys: [RightKitLauncherAppHotkey]
    public var quicklinks: [RightKitLauncherQuicklink]
    public var snippets: [RightKitLauncherSnippet]
    public var commands: [RightKitLauncherCommand]
    public var notesEnabled: Bool
    public var shortcutAliases: [RightKitLauncherShortcutAlias]
    public var shortcutHotkeys: [RightKitLauncherShortcutHotkey]

    public init() {
        notesEnabled = true
        pinnedApps = []
        fileFolders = []
        appHotkeys = []
        quicklinks = []
        snippets = []
        commands = []
        shortcutAliases = []
        shortcutHotkeys = []
    }

    private enum CodingKeys: String, CodingKey {
        case pinnedApps, fileFolders, appHotkeys, quicklinks, snippets, commands, notesEnabled
        case shortcutAliases, shortcutHotkeys
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        pinnedApps = try container.decodeIfPresent([String].self, forKey: .pinnedApps) ?? []
        fileFolders = try container.decodeIfPresent([String].self, forKey: .fileFolders) ?? []
        appHotkeys = try container.decodeIfPresent([RightKitLauncherAppHotkey].self, forKey: .appHotkeys) ?? []
        quicklinks = try container.decodeIfPresent([RightKitLauncherQuicklink].self, forKey: .quicklinks) ?? []
        snippets = try container.decodeIfPresent([RightKitLauncherSnippet].self, forKey: .snippets) ?? []
        commands = try container.decodeIfPresent([RightKitLauncherCommand].self, forKey: .commands) ?? []
        notesEnabled = try container.decodeIfPresent(Bool.self, forKey: .notesEnabled) ?? true
        let aliases = try container.decodeIfPresent(
            [RightKitLauncherShortcutAlias].self, forKey: .shortcutAliases) ?? []
        shortcutAliases = RightKitLauncherShortcutAlias.usable(aliases)
        shortcutHotkeys = try container.decodeIfPresent(
            [RightKitLauncherShortcutHotkey].self, forKey: .shortcutHotkeys) ?? []
    }

    public static func decode(_ json: String) -> RightKitLauncherConfig {
        guard !json.isEmpty, let data = json.data(using: .utf8),
              let config = try? JSONDecoder().decode(RightKitLauncherConfig.self, from: data)
        else { return RightKitLauncherConfig() }
        return config
    }

    /// Whether notes can be used: the launcher is on and its stored setup keeps them on.
    public static func notesOn(launcherOn: Bool, json: String) -> Bool {
        launcherOn && decode(json).notesEnabled
    }

    public func encoded() -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        guard let data = try? encoder.encode(self) else { return "" }
        return String(decoding: data, as: UTF8.self)
    }
}

/// Expands `{snippet:name}` references, eight deep at most and never into itself.
public enum RightKitSnippetNesting {
    public static func expand(_ body: String, snippets: [RightKitLauncherSnippet],
                              visiting: [String] = []) -> String {
        guard visiting.count < 8 else { return body }
        var output = ""
        var rest = Substring(body)
        let marker = "{snippet:"
        while let start = rest.range(of: marker) {
            output += rest[..<start.lowerBound]
            let afterMarker = rest[start.upperBound...]
            guard let close = afterMarker.firstIndex(of: "}") else {
                output += rest[start.lowerBound...]
                rest = ""
                break
            }
            let name = afterMarker[..<close].trimmingCharacters(in: .whitespaces)
            let key = name.lowercased()
            let reference = String(rest[start.lowerBound...close])
            let open = { (word: String) in !word.isEmpty && visiting.contains(word.lowercased()) }
            if !key.isEmpty,
               let target = snippets.first(where: {
                   $0.name.lowercased() == key || $0.keyword.lowercased() == key
               }),
               !open(target.name), !open(target.keyword) {
                let own = target.name.isEmpty ? target.keyword : target.name
                output += expand(target.body, snippets: snippets, visiting: visiting + [own.lowercased()])
            } else {
                output += reference
            }
            rest = afterMarker[afterMarker.index(after: close)...]
        }
        output += rest
        return output
    }

    /// The body of a snippet with its references filled in. Nil for an empty body and for one that
    /// still asks for an argument: neither can expand where it is typed.
    static func inPlaceBody(_ snippet: RightKitLauncherSnippet, snippets: [RightKitLauncherSnippet]) -> String? {
        guard !snippet.body.isEmpty else { return nil }
        let nested = expand(
            snippet.body, snippets: snippets,
            visiting: [snippet.name.lowercased(), snippet.keyword.lowercased()].filter { !$0.isEmpty })
        return nested.contains("{argument}") ? nil : nested
    }

    /// What typing `keyword` expands to, its other placeholders still in it.
    public static func inPlaceBody(forKeyword keyword: String, in snippets: [RightKitLauncherSnippet]) -> String? {
        snippets.first { $0.keyword == keyword && !$0.body.isEmpty }.flatMap { inPlaceBody($0, snippets: snippets) }
    }

    /// The keywords of the snippets that can expand where they are typed.
    public static func inPlaceKeywords(in snippets: [RightKitLauncherSnippet]) -> [String] {
        snippets.filter { inPlaceBody($0, snippets: snippets) != nil }.map(\.keyword)
    }
}
