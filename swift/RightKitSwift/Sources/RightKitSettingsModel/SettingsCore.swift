import Foundation
import RightKitEngineClient
import RightKitHub

/// The settings value. A value it cannot decode reads as `.null`, so one bad entry does not fail the whole state.
public enum SettingsJSON: Sendable, Equatable, Codable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([SettingsJSON])
    case object([String: SettingsJSON])

    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let value = try? container.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else if let value = try? container.decode([SettingsJSON].self) {
            self = .array(value)
        } else if let value = try? container.decode([String: SettingsJSON].self) {
            self = .object(value)
        } else {
            self = .null
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .null: try container.encodeNil()
        case .bool(let value): try container.encode(value)
        case .number(let value): try container.encode(value)
        case .string(let value): try container.encode(value)
        case .array(let value): try container.encode(value)
        case .object(let value): try container.encode(value)
        }
    }
}

public extension SettingsJSON {
    public var boolValue: Bool? {
        if case .bool(let value) = self { return value }
        return nil
    }

    public var stringValue: String? {
        if case .string(let value) = self { return value }
        return nil
    }

    public var numberValue: Double? {
        if case .number(let value) = self, value.isFinite { return value }
        return nil
    }

    var scalarText: String? {
        switch self {
        case .bool(let value): return value ? "true" : "false"
        case .number(let value): return SettingsFormat.number(value)
        case .string(let value): return value
        default: return nil
        }
    }

    public var stringList: [String] {
        switch self {
        case .array(let items):
            return items.map { $0.scalarText ?? "" }
        case .string(let text):
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.isEmpty { return [] }
            if let decoded = try? JSONDecoder().decode([String].self, from: Data(text.utf8)) {
                return decoded
            }
            return []
        default:
            return []
        }
    }

    public static func strings(_ list: [String]) -> SettingsJSON {
        .array(list.map { SettingsJSON.string($0) })
    }
}

public enum SettingsPlatform {
    public static let isWindows: Bool = {
        #if os(Windows)
        return true
        #else
        return false
        #endif
    }()
}

public enum SettingsFormat {
    public static func number(_ value: Double) -> String {
        if value == value.rounded(), abs(value) < 1e15 {
            return String(Int64(value))
        }
        return String(value)
    }

    public static func twoDecimals(_ value: Double) -> String {
        let cents = Int((value * 100).rounded())
        let whole = cents / 100
        let rest = abs(cents % 100)
        return "\(whole).\(rest < 10 ? "0" : "")\(rest)"
    }

    public static func percent(_ fraction: Double) -> String {
        "\(Int((fraction * 100).rounded()))%"
    }

    public static func describe(_ error: any Error) -> String {
        if let engine = error as? EngineError { return engine.message }
        if let platform = error as? HubPlatformError { return platform.description }
        return String(describing: error)
    }
}

/// A published list of strings and the value each edit writes back, in the form it was published in.
public struct SettingsListValue: Sendable, Equatable {
    public let items: [String]
    private let asText: Bool

    public init(_ published: SettingsJSON?) {
        items = published?.stringList ?? []
        asText = published?.stringValue != nil
    }

    public func value(_ items: [String]) -> SettingsJSON { SettingsRules.encodeList(items, asText: asText) }

    public func removing(at index: Int) -> SettingsJSON {
        var next = items
        next.remove(at: index)
        return value(next)
    }

    public func adding(_ item: String) -> SettingsJSON { value(items + [item]) }

    /// Nil when the item is already listed.
    public func addingNew(_ item: String, caseInsensitive: Bool = false) -> SettingsJSON? {
        let listed = items.contains {
            caseInsensitive ? $0.caseInsensitiveCompare(item) == .orderedSame : $0 == item
        }
        return listed ? nil : adding(item)
    }
}

/// Pure rules the settings screens share: shortcut text, number stepping, list storage, names.
public enum SettingsRules {
    public static func nudged(_ value: Double, by direction: Double, step: Double, min: Double, max: Double) -> Double {
        let stepped = ((value / step).rounded() + direction) * step
        let clamped = Swift.min(max, Swift.max(min, stepped))
        return (clamped * 100).rounded() / 100
    }

    public static func clampedWhole(_ parsed: Double, min: Double, max: Double) -> Double {
        Swift.min(max, Swift.max(min, parsed.rounded()))
    }

    /// Whether a stepper has room left in a direction.
    public static func canStep(_ value: Double, by direction: Double, min: Double, max: Double) -> Bool {
        direction < 0 ? value > min + 0.0001 : value < max - 0.0001
    }

    /// The value a slider writes when it is let go, to two decimals; nil when it did not move.
    public static func slid(_ value: Double, from published: Double) -> Double? {
        let rounded = (value * 100).rounded() / 100
        return abs(rounded - published) > 0.0001 ? rounded : nil
    }

    /// The whole number typed in a field, held to its limits; nil when the text is not a number.
    public static func typedWhole(_ text: String, min: Int, max: Int) -> Double? {
        guard let parsed = Double(text.trimmingCharacters(in: .whitespaces)), parsed.isFinite else { return nil }
        return clampedWhole(parsed, min: Double(min), max: Double(max))
    }

    /// The trimmed text of a field; nil when it is blank.
    public static func typedEntry(_ text: String) -> String? {
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        return trimmed.isEmpty ? nil : trimmed
    }

    /// The trimmed text of a field; nil when it is still the stored text.
    public static func changed(_ draft: String, from stored: String) -> String? {
        let trimmed = draft.trimmingCharacters(in: .whitespaces)
        return trimmed == stored ? nil : trimmed
    }

    /// Every setting of the groups by its key.
    public static func settingsByKey(_ groups: [HubSettingsGroup]) -> [String: HubSetting] {
        Dictionary(groups.flatMap(\.settings).map { ($0.key, $0) }, uniquingKeysWith: { $1 })
    }

    /// The entries of a one-per-line text: trimmed, with empty lines dropped.
    public static func listLines(_ text: String) -> [String] {
        text.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    /// The stored form of a string list: a JSON array, or the same array as text when `asText`.
    public static func encodeList(_ list: [String], asText: Bool) -> SettingsJSON {
        if asText {
            let data = (try? JSONEncoder().encode(list)) ?? Data("[]".utf8)
            return .string(String(decoding: data, as: UTF8.self))
        }
        return SettingsJSON.strings(list)
    }

    /// Splits a camelCase key into words, capitalising the first letter and lower-casing the
    /// capitals that follow a space.
    public static func humanise(_ raw: String) -> String {
        var spaced = ""
        var previous: Character?
        for character in raw {
            if let before = previous, before.isLowercase, character.isUppercase { spaced.append(" ") }
            spaced.append(character)
            previous = character
        }
        var out = ""
        var first = true
        var afterSpace = false
        for character in spaced {
            if first {
                out.append(contentsOf: String(character).uppercased())
                first = false
            } else if afterSpace && character.isUppercase {
                out.append(contentsOf: String(character).lowercased())
            } else {
                out.append(character)
            }
            afterSpace = character == " "
        }
        return out
    }

    /// The bundle identifier of an `.app` bundle, or nil for anything else.
    public static func bundleIdentifier(at url: URL) -> String? {
        guard url.pathExtension.lowercased() == "app" else { return nil }
        return Bundle(url: url)?.bundleIdentifier
    }

    /// The ISO 8601 date of a timestamp, with or without fractional seconds.
    public static func parseISO(_ text: String) -> Date? {
        let fractional = ISO8601DateFormatter()
        fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let date = fractional.date(from: text) { return date }
        return ISO8601DateFormatter().date(from: text)
    }

    /// A stored shortcut as it is shown: named keys in the host's words, a single character in capitals, any other key
    /// with a capital first letter.
    public static func shortcutDisplay(_ raw: String, names: [String: String], separator: String) -> String {
        raw.split(separator: "+").map { part in
            let text = String(part)
            if let name = names[text] { return name }
            if text.count == 1 { return text.uppercased() }
            return String(text.prefix(1)).uppercased() + String(text.dropFirst())
        }.joined(separator: separator)
    }

    public static let namedShortcutKeys: Set<String> = [
        "left", "right", "up", "down", "return", "space", "delete", "tab", "-", "=", "[", "]", ",", ".", "/", ";", "'", "\\", "`",
    ]

    /// A shortcut in the canonical `ctrl+opt+shift+cmd+key` form, or nil when it is not valid.
    public static func normalizeShortcut(_ raw: String, optionName: String, allowCommand: Bool) -> String? {
        var mods: Set<String> = []
        var key = ""
        let separators = CharacterSet(charactersIn: "+ ,").union(.whitespaces)
        let parts = raw.lowercased().components(separatedBy: separators).filter { !$0.isEmpty }
        for part in parts {
            switch part {
            case "ctrl", "control", "ctl": mods.insert("ctrl")
            case "opt", "option", "alt": mods.insert("opt")
            case "shift": mods.insert("shift")
            case "cmd", "command": mods.insert("cmd")
            case "enter": key = "return"
            case "backspace": key = "delete"
            default:
                if !key.isEmpty { return nil }
                key = part
            }
        }
        if mods.isEmpty || key.isEmpty { return nil }
        if !allowCommand && mods.contains("cmd") { return nil }
        let single = key.count == 1 && (key.first?.isLetter == true || key.first?.isNumber == true)
        if !single && !namedShortcutKeys.contains(key) { return nil }
        var ordered: [String] = []
        for mod in ["ctrl", "opt", "shift", "cmd"] where mods.contains(mod) {
            ordered.append(mod == "opt" ? optionName : mod)
        }
        return (ordered + [key]).joined(separator: "+")
    }
}
