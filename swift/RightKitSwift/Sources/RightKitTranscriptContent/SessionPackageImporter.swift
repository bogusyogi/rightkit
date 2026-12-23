import Foundation

public struct RightKitPackagedJournalEvent: Codable, Equatable, Sendable {
    public let sequence: UInt64
    public let nonce: String
    public let kind: RightKitJSONValue

    public init(sequence: UInt64, nonce: String, kind: RightKitJSONValue) {
        self.sequence = sequence
        self.nonce = nonce
        self.kind = kind
    }
}

public struct RightKitWorkspaceIdentity: Codable, Equatable, Sendable {
    public let name: String
    public let identityKey: String?

    public init(name: String, identityKey: String? = nil) {
        self.name = name
        self.identityKey = identityKey
    }
}

public struct RightKitTargetMetadata: Codable, Equatable, Sendable {
    public let target: String
    public let hostLabel: String?

    public init(target: String, hostLabel: String? = nil) {
        self.target = target
        self.hostLabel = hostLabel
    }
}

public struct RightKitSessionPackage: Codable, Equatable, Sendable {
    public let schemaVersion: UInt32
    public let sessionId: String
    public let workspace: RightKitWorkspaceIdentity
    public let sourceTarget: RightKitTargetMetadata
    public let events: [RightKitPackagedJournalEvent]
    public let cursor: UInt64
    public let exportedAtMs: UInt64
}

public enum RightKitSessionPackageImportError: Error, LocalizedError, Sendable, Equatable {
    case unsupportedSchemaVersion(found: UInt32, maxSupported: UInt32)
    case inconsistentCursor
    case malformed(String)

    public var errorDescription: String? {
        switch self {
        case .unsupportedSchemaVersion(let found, let maxSupported):
            return "This session package uses schema version \(found), newer than the "
                + "highest version this app supports (\(maxSupported)). Update the app "
                + "before importing it."
        case .inconsistentCursor:
            return "This session package's transcript does not match its saved position."
        case .malformed(let reason):
            return "This session package could not be read: \(reason)"
        }
    }
}

public enum RightKitSessionPackageImporter {
    public static let maxSupportedSchemaVersion: UInt32 = 1

    private struct VersionProbe: Decodable {
        let schemaVersion: UInt32
    }

    public static func decode(_ data: Data) throws -> RightKitSessionPackage {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase

        let probe: VersionProbe
        do {
            probe = try decoder.decode(VersionProbe.self, from: data)
        } catch {
            throw RightKitSessionPackageImportError.malformed(String(describing: error))
        }
        guard probe.schemaVersion <= maxSupportedSchemaVersion else {
            throw RightKitSessionPackageImportError.unsupportedSchemaVersion(
                found: probe.schemaVersion,
                maxSupported: maxSupportedSchemaVersion
            )
        }

        let package: RightKitSessionPackage
        do {
            package = try decoder.decode(RightKitSessionPackage.self, from: data)
        } catch {
            throw RightKitSessionPackageImportError.malformed(String(describing: error))
        }

        var lastSequence: UInt64 = 0
        for event in package.events {
            if event.sequence == 0 {
                throw RightKitSessionPackageImportError.inconsistentCursor
            }
            if lastSequence != 0 && event.sequence <= lastSequence {
                throw RightKitSessionPackageImportError.inconsistentCursor
            }
            lastSequence = event.sequence
        }
        if let last = package.events.last, last.sequence > package.cursor {
            throw RightKitSessionPackageImportError.inconsistentCursor
        }

        return package
    }
}

public enum RightKitJSONValue: Codable, Equatable, Sendable {
    case string(String)
    case number(Double)
    case bool(Bool)
    case object([String: RightKitJSONValue])
    case array([RightKitJSONValue])
    case null

    public init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let value = try? container.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else if let value = try? container.decode([String: RightKitJSONValue].self) {
            self = .object(value)
        } else if let value = try? container.decode([RightKitJSONValue].self) {
            self = .array(value)
        } else {
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Unsupported JSON value"
            )
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .string(let value): try container.encode(value)
        case .number(let value): try container.encode(value)
        case .bool(let value): try container.encode(value)
        case .object(let value): try container.encode(value)
        case .array(let value): try container.encode(value)
        case .null: try container.encodeNil()
        }
    }
}
