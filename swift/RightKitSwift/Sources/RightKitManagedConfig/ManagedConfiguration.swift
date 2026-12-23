import Foundation

public struct ManagedConnectionPreset: Codable, Sendable, Equatable, Identifiable {
    public enum Kind: String, Codable, Sendable, CaseIterable {
        case providerBaseURL = "provider-base-url"
    }

    public var id: String { Self.identity(kind: kind, endpoint: endpoint) }

    public let kind: Kind
    public let displayName: String
    public let endpoint: String
    public let secretSlotKind: String?
    public let secretSlotID: String?

    public init(
        kind: Kind,
        displayName: String,
        endpoint: String,
        secretSlotKind: String? = nil,
        secretSlotID: String? = nil
    ) {
        self.kind = kind
        self.displayName = displayName
        self.endpoint = endpoint
        self.secretSlotKind = secretSlotKind
        self.secretSlotID = secretSlotID
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: ManagedConfigurationCodingKey.self)
        let permitted: Set<String> = [
            "kind", "displayName", "endpoint", "secretSlotKind", "secretSlotID"
        ]
        guard Set(container.allKeys.map(\.stringValue)).isSubset(of: permitted) else {
            throw DecodingError.dataCorrupted(
                .init(codingPath: decoder.codingPath, debugDescription: "Managed presets cannot carry unknown or secret fields.")
            )
        }
        let kind = try container.decode(Kind.self, forKey: .kind)
        let displayName = try container.decode(String.self, forKey: .displayName)
        let endpoint = try container.decode(String.self, forKey: .endpoint)
        let secretSlotKind = try container.decodeIfPresent(String.self, forKey: .secretSlotKind)
        let secretSlotID = try container.decodeIfPresent(String.self, forKey: .secretSlotID)
        self.init(
            kind: kind,
            displayName: displayName,
            endpoint: endpoint,
            secretSlotKind: secretSlotKind,
            secretSlotID: secretSlotID
        )
    }

    static func identity(kind: Kind, endpoint: String) -> String {
        let host = URL(string: endpoint)?.host?.lowercased() ?? endpoint.lowercased()
        return "\(kind.rawValue)::\(host)"
    }
}

public struct ManagedConfigurationPayload: Codable, Sendable, Equatable {
    public let presets: [ManagedConnectionPreset]

    public init(presets: [ManagedConnectionPreset]) {
        self.presets = presets
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: ManagedConfigurationCodingKey.self)
        guard Set(container.allKeys.map(\.stringValue)) == ["presets"] else {
            throw DecodingError.dataCorrupted(
                .init(codingPath: decoder.codingPath, debugDescription: "Managed configuration only accepts presets.")
            )
        }
        presets = try container.decode([ManagedConnectionPreset].self, forKey: .presets)
    }
}

private struct ManagedConfigurationCodingKey: CodingKey, Hashable {
    let stringValue: String
    let intValue: Int?

    init?(stringValue: String) {
        self.stringValue = stringValue
        intValue = nil
    }

    init?(intValue: Int) {
        stringValue = String(intValue)
        self.intValue = intValue
    }

    static let kind = ManagedConfigurationCodingKey(stringValue: "kind")!
    static let displayName = ManagedConfigurationCodingKey(stringValue: "displayName")!
    static let endpoint = ManagedConfigurationCodingKey(stringValue: "endpoint")!
    static let secretSlotKind = ManagedConfigurationCodingKey(stringValue: "secretSlotKind")!
    static let secretSlotID = ManagedConfigurationCodingKey(stringValue: "secretSlotID")!
    static let presets = ManagedConfigurationCodingKey(stringValue: "presets")!
}

public enum ManagedConfigurationValidator {
    public static func validate(_ preset: ManagedConnectionPreset) -> ManagedConnectionPreset? {
        let trimmedName = preset.displayName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedName.isEmpty else { return nil }

        guard let url = URL(string: preset.endpoint),
            let scheme = url.scheme?.lowercased(),
            scheme == "https",
            let host = url.host, !host.isEmpty
        else { return nil }

        if url.user != nil || url.password != nil { return nil }
        let secretQueryKeys: Set<String> = [
            "token", "accesstoken", "refreshtoken", "idtoken", "apikey",
            "authorization", "password", "credential", "secret"
        ]
        if URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.contains(where: { item in
            let normalized = item.name.lowercased().filter { $0.isLetter || $0.isNumber }
            return secretQueryKeys.contains(normalized)
        }) == true {
            return nil
        }

        let slotKind = preset.secretSlotKind?.trimmingCharacters(in: .whitespacesAndNewlines)
        let slotID = preset.secretSlotID?.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (slotKind == nil) == (slotID == nil),
            slotKind.map({ !$0.isEmpty }) ?? true,
            slotID.map({ !$0.isEmpty }) ?? true
        else { return nil }

        return ManagedConnectionPreset(
            kind: preset.kind,
            displayName: trimmedName,
            endpoint: preset.endpoint,
            secretSlotKind: slotKind,
            secretSlotID: slotID
        )
    }

    public static func validateAndDedup(_ raw: [ManagedConnectionPreset]) -> [ManagedConnectionPreset] {
        var seen = Set<String>()
        var result: [ManagedConnectionPreset] = []
        for candidate in raw {
            guard let valid = validate(candidate) else { continue }
            guard seen.insert(valid.id).inserted else { continue }
            result.append(valid)
        }
        return result
    }
}
