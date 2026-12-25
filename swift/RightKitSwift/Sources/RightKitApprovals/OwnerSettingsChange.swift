import CryptoKit
import Foundation

public struct OwnerSettingsWords: Sendable {
    public let on: String
    public let off: String
    public let emptyList: String
    public let items: @Sendable (Int) -> String
    /// The prompt sentence for a setting's label and its new value.
    public let reason: @Sendable (String, String) -> String

    public init(
        on: String, off: String, emptyList: String, items: @escaping @Sendable (Int) -> String,
        reason: @escaping @Sendable (String, String) -> String
    ) {
        self.on = on
        self.off = off
        self.emptyList = emptyList
        self.items = items
        self.reason = reason
    }
}

/// A settings change the owner is asked to sign, taken from the engine's command only when its action
/// hash is the hash of the shown key and value.
public struct OwnerSettingsChange: Equatable, Sendable {
    public let key: String
    public let label: String
    public let valueText: String
    public let challenge: String
    public let action: String
    public let client: String
    /// The sentence the system prompt shows.
    public let reason: String

    private static func lowerHex(_ value: String?, _ count: Int) -> String? {
        guard let value, value.count == count,
              value.allSatisfy({ $0.isASCII && $0.isHexDigit && !$0.isUppercase }) else { return nil }
        return value
    }

    private static func shown(_ text: String, limit: Int) -> String {
        // Format characters include the direction overrides that would reorder the sentence around them.
        let hidden: [Unicode.GeneralCategory] = [.control, .format, .lineSeparator, .paragraphSeparator]
        let clean = String(text.unicodeScalars.map { hidden.contains($0.properties.generalCategory) ? " " : Character($0) })
        guard clean.count > limit else { return clean }
        return String(clean.prefix(limit)) + "\u{2026}"
    }

    private static func jsonString(_ text: String) -> String {
        var out = "\""
        for scalar in text.unicodeScalars {
            switch scalar {
            case "\"": out += "\\\""
            case "\\": out += "\\\\"
            case "\u{08}": out += "\\b"
            case "\u{09}": out += "\\t"
            case "\u{0A}": out += "\\n"
            case "\u{0C}": out += "\\f"
            case "\u{0D}": out += "\\r"
            default:
                if scalar.value < 0x20 {
                    out += String(format: "\\u%04x", scalar.value)
                } else {
                    out.unicodeScalars.append(scalar)
                }
            }
        }
        return out + "\""
    }

    private static func canonical(_ value: Any, words: OwnerSettingsWords) -> (json: String, text: String)? {
        if let string = value as? String {
            return (jsonString(string), "\u{201C}\(shown(string, limit: 40))\u{201D}")
        }
        if let number = value as? NSNumber {
            if CFGetTypeID(number) == CFBooleanGetTypeID() {
                return number.boolValue ? ("true", words.on) : ("false", words.off)
            }
            let double = number.doubleValue
            guard double.isFinite, double == double.rounded(), abs(double) <= 9_007_199_254_740_992 else { return nil }
            return (String(Int64(double)), String(Int64(double)))
        }
        if let list = value as? [Any] {
            guard list.count <= 256 else { return nil }
            var parts: [String] = []
            var texts: [String] = []
            for item in list {
                guard !(item is [Any]), let part = canonical(item, words: words) else { return nil }
                parts.append(part.json)
                texts.append(part.text)
            }
            let text = list.isEmpty ? words.emptyList
                : "\(words.items(list.count)): \(shown(texts.joined(separator: ", "), limit: 300))"
            return ("[" + parts.joined(separator: ",") + "]", text)
        }
        return nil
    }

    static func action(key: String, valueJSON: String, domain: String) -> String {
        let valueHash = ApprovalDigest.hex(SHA256.hash(data: Data(valueJSON.utf8)))
        let text = "\(domain)\nkey:\(key)\nvalue:\(valueHash)"
        return ApprovalDigest.hex(SHA256.hash(data: Data(text.utf8)))
    }

    /// `domain` is the first line of the signed action text.
    public static func parse(_ command: [String: Any], domain: String, words: OwnerSettingsWords) -> OwnerSettingsChange? {
        guard command["kind"] as? String == "settings",
              let challenge = lowerHex(command["challenge"] as? String, 32),
              let action = lowerHex(command["action"] as? String, 64),
              let client = command["client"] as? String, client.hasPrefix("engine:"), client.count <= 80,
              client.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || ":._-".contains($0)) }),
              let key = command["key"] as? String, (1...64).contains(key.count),
              key.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || "._-".contains($0)) }),
              let rawLabel = command["label"] as? String,
              case let label = shown(rawLabel.trimmingCharacters(in: .whitespacesAndNewlines), limit: 60),
              !label.isEmpty,
              let value = command["value"], !(value is NSNull),
              let written = canonical(value, words: words),
              Self.action(key: key, valueJSON: written.json, domain: domain) == action
        else { return nil }
        return OwnerSettingsChange(
            key: key, label: label, valueText: written.text,
            challenge: challenge, action: action, client: client,
            // The label is the command's own word and nothing signs it, so the signed key is shown with it.
            reason: words.reason("\(label) [\(key)]", written.text))
    }
}
