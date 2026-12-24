import Foundation

/// The launcher lists as a settings page edits them. Reading is lenient field by field, so a row
/// that is half typed or wrongly typed is kept for editing and does not empty the other lists.
public struct SettingsLauncherConfig: Codable, Equatable, Sendable {
    public struct AppHotkey: Codable, Equatable, Sendable {
        public var path = ""
        public var hotkey = ""

        public init() {}

        public init(from decoder: any Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            path = (try? container.decodeIfPresent(String.self, forKey: .path)) ?? ""
            hotkey = (try? container.decodeIfPresent(String.self, forKey: .hotkey)) ?? ""
        }
    }

    public struct Quicklink: Codable, Equatable, Sendable {
        public var name = ""
        public var keyword = ""
        public var template = ""

        public init() {}

        public init(from decoder: any Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            name = (try? container.decodeIfPresent(String.self, forKey: .name)) ?? ""
            keyword = (try? container.decodeIfPresent(String.self, forKey: .keyword)) ?? ""
            template = (try? container.decodeIfPresent(String.self, forKey: .template)) ?? ""
        }
    }

    public struct Snippet: Codable, Equatable, Sendable {
        public var name = ""
        public var keyword = ""
        public var body = ""

        public init() {}

        public init(from decoder: any Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            name = (try? container.decodeIfPresent(String.self, forKey: .name)) ?? ""
            keyword = (try? container.decodeIfPresent(String.self, forKey: .keyword)) ?? ""
            body = (try? container.decodeIfPresent(String.self, forKey: .body)) ?? ""
        }
    }

    public struct Command: Codable, Equatable, Sendable {
        public var name = ""
        public var keyword = ""
        public var command = ""
        public var hotkey = ""

        public init() {}

        public init(from decoder: any Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            name = (try? container.decodeIfPresent(String.self, forKey: .name)) ?? ""
            keyword = (try? container.decodeIfPresent(String.self, forKey: .keyword)) ?? ""
            command = (try? container.decodeIfPresent(String.self, forKey: .command)) ?? ""
            hotkey = (try? container.decodeIfPresent(String.self, forKey: .hotkey)) ?? ""
        }
    }

    public struct Alias: Codable, Equatable, Sendable {
        public var shortcut = ""
        public var alias = ""

        public init() {}

        public init(shortcut: String, alias: String) {
            self.shortcut = shortcut
            self.alias = alias
        }

        public init(from decoder: any Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            shortcut = (try? container.decodeIfPresent(String.self, forKey: .shortcut)) ?? ""
            alias = (try? container.decodeIfPresent(String.self, forKey: .alias)) ?? ""
        }
    }

    public struct ShortcutHotkey: Codable, Equatable, Sendable {
        public var shortcut = ""
        public var hotkey = ""

        public init() {}

        public init(from decoder: any Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            shortcut = (try? container.decodeIfPresent(String.self, forKey: .shortcut)) ?? ""
            hotkey = (try? container.decodeIfPresent(String.self, forKey: .hotkey)) ?? ""
        }
    }

    public var pinnedApps: [String] = []
    public var fileFolders: [String] = []
    public var appHotkeys: [AppHotkey] = []
    public var quicklinks: [Quicklink] = []
    public var snippets: [Snippet] = []
    public var commands: [Command] = []
    public var notesEnabled = true
    public var shortcutAliases: [Alias] = []
    public var shortcutHotkeys: [ShortcutHotkey] = []

    public init() {}

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        pinnedApps = (try? container.decodeIfPresent([String].self, forKey: .pinnedApps)) ?? []
        fileFolders = (try? container.decodeIfPresent([String].self, forKey: .fileFolders)) ?? []
        appHotkeys = (try? container.decodeIfPresent([AppHotkey].self, forKey: .appHotkeys)) ?? []
        quicklinks = (try? container.decodeIfPresent([Quicklink].self, forKey: .quicklinks)) ?? []
        snippets = (try? container.decodeIfPresent([Snippet].self, forKey: .snippets)) ?? []
        commands = (try? container.decodeIfPresent([Command].self, forKey: .commands)) ?? []
        notesEnabled = (try? container.decodeIfPresent(Bool.self, forKey: .notesEnabled)) ?? true
        shortcutAliases = (try? container.decodeIfPresent([Alias].self, forKey: .shortcutAliases)) ?? []
        shortcutHotkeys = (try? container.decodeIfPresent([ShortcutHotkey].self, forKey: .shortcutHotkeys)) ?? []
    }

    public static func parse(_ raw: String) -> SettingsLauncherConfig {
        if raw.isEmpty { return SettingsLauncherConfig() }
        return (try? JSONDecoder().decode(SettingsLauncherConfig.self, from: Data(raw.utf8))) ?? SettingsLauncherConfig()
    }

    public func json() -> String {
        guard let data = try? JSONEncoder().encode(self) else { return "{}" }
        return String(decoding: data, as: UTF8.self)
    }

    public enum AliasIssue: Sendable, Equatable {
        case missing, invalid, taken
    }

    public static func aliasIssue(_ list: [Alias], _ index: Int) -> AliasIssue? {
        let shortcut = list[index].shortcut.trimmingCharacters(in: .whitespaces)
        let alias = list[index].alias.trimmingCharacters(in: .whitespaces)
        if shortcut.isEmpty || alias.isEmpty { return .missing }
        let allowed = alias.count <= 16 && alias.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber) }
        if !allowed { return .invalid }
        let taken = list.enumerated().contains { other in
            other.offset != index && other.element.alias.trimmingCharacters(in: .whitespaces).lowercased() == alias.lowercased()
        }
        return taken ? .taken : nil
    }

    public var aliasesUsable: Bool {
        shortcutAliases.indices.allSatisfy { Self.aliasIssue(shortcutAliases, $0) == nil }
    }

    /// The config as it is saved: every alias row without surrounding spaces.
    public func trimmingAliases() -> SettingsLauncherConfig {
        var next = self
        next.shortcutAliases = next.shortcutAliases.map { Self.trimmed($0.shortcut, $0.alias) }
        return next
    }

    public static func trimmed(_ shortcut: String, _ alias: String) -> Alias {
        Alias(
            shortcut: shortcut.trimmingCharacters(in: .whitespaces),
            alias: alias.trimmingCharacters(in: .whitespaces))
    }

    /// Whether either field of a new alias row has been typed in.
    public static func aliasTyped(shortcut: String, alias: String) -> Bool {
        let row = trimmed(shortcut, alias)
        return !row.shortcut.isEmpty || !row.alias.isEmpty
    }

    /// The trimmed alias to add, or nil when nothing is typed or it has a problem.
    public static func newAlias(_ existing: [Alias], shortcut: String, alias: String) -> Alias? {
        guard aliasTyped(shortcut: shortcut, alias: alias),
            newAliasIssue(existing, shortcut: shortcut, alias: alias) == nil
        else { return nil }
        return trimmed(shortcut, alias)
    }

    /// The problem a new alias would have next to the existing ones; nil while nothing is typed.
    public static func newAliasIssue(_ existing: [Alias], shortcut: String, alias: String) -> AliasIssue? {
        if !aliasTyped(shortcut: shortcut, alias: alias) { return nil }
        let candidate = existing + [Alias(shortcut: shortcut, alias: alias)]
        return aliasIssue(candidate, candidate.count - 1)
    }
}

/// The launcher lists while they are edited, next to what is saved.
public struct SettingsLauncherDraft: Sendable, Equatable {
    public var config: SettingsLauncherConfig
    private let saved: SettingsLauncherConfig

    public init(_ raw: String) {
        saved = SettingsLauncherConfig.parse(raw)
        config = saved
    }

    public var isDirty: Bool { config != saved }
    public var canSave: Bool { isDirty && config.aliasesUsable }
    /// The text to save.
    public var text: String { config.trimmingAliases().json() }

    /// One text of a row. A row that is gone reads empty and takes no text, since a field can
    /// outlive its row by one update.
    public subscript<Row>(
        list: WritableKeyPath<SettingsLauncherConfig, [Row]>, index: Int, field: WritableKeyPath<Row, String>
    ) -> String {
        get { config[keyPath: list].indices.contains(index) ? config[keyPath: list][index][keyPath: field] : "" }
        set {
            guard config[keyPath: list].indices.contains(index) else { return }
            config[keyPath: list][index][keyPath: field] = newValue
        }
    }

    public mutating func remove<Row>(_ index: Int, from list: WritableKeyPath<SettingsLauncherConfig, [Row]>) {
        guard config[keyPath: list].indices.contains(index) else { return }
        config[keyPath: list].remove(at: index)
    }
}

/// The count and size of a clipboard history, as numbers ready to be worded.
public struct SettingsClipboardUsage: Sendable, Equatable {
    public enum Size: Sendable, Equatable {
        case underOneMegabyte
        case megabytes(String)
    }

    public let items: Int
    public let size: Size

    public init(count: Double, bytes: Double) {
        items = Int(count)
        let megabyte = 1024.0 * 1024.0
        if bytes < megabyte && bytes > 0 {
            size = .underOneMegabyte
            return
        }
        let value = bytes / megabyte
        let rounded = bytes < 10 * megabyte ? ((value * 10).rounded() / 10) : value.rounded()
        let text = bytes < 10 * megabyte ? "\(Int(rounded)).\(Int((rounded * 10).rounded()) % 10)" : "\(Int(rounded))"
        size = .megabytes(text)
    }
}
