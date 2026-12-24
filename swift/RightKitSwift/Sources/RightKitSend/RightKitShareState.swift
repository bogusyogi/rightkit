import Foundation

/// The state file the share engine publishes, as a host app reads it.
public struct RightKitShareDevice: Decodable, Equatable, Sendable {
    public let fingerprint: String
    public let alias: String
    public let deviceType: String?
    public let deviceModel: String?
    public let ip: String?
    public let state: String?
    public let path: String?
    public var `protocol`: String?

    /// How a device is reached now.
    public enum Route: Sendable { case nearby, direct, relay, offline }

    public var route: Route {
        if isOffline { return .offline }
        switch path {
        case "relay": return .relay
        case "direct": return .direct
        default: return .nearby
        }
    }

    public var isPaired: Bool { `protocol` == "mesh" }
    public var isOffline: Bool { isPaired && (path == nil || path == "") }
    public var isDesktopPeer: Bool { isPaired && (deviceModel == "macOS" || deviceModel == "Windows") }
    public var isComputer: Bool { isDesktopPeer || (isPaired && deviceModel == "Linux") }

    public var shortName: String {
        var name = alias.trimmingCharacters(in: .whitespaces)
        if name.isEmpty { return alias }
        if let dot = name.firstIndex(of: "."), dot != name.startIndex { name = String(name[..<dot]) }
        let isHostName = name == name.uppercased() && name.contains("-")
        if isHostName, let last = name.split(separator: "-").last {
            return String(last).capitalized
        }
        if name.contains("-") || name.contains(" ") {
            if let first = name.split(whereSeparator: { $0 == "-" || $0 == " " }).first {
                name = String(first)
            }
        }
        return name == name.uppercased() ? name.capitalized : name
    }

    public var canSend: Bool { state != "deny" }
}

private struct Lossy<T: Decodable>: Decodable {
    public let value: T?
    public init(from decoder: Decoder) throws { value = try? T(from: decoder) }
}

public struct RightKitShareTrust: Decodable, Equatable, Sendable {
    public var defaultState: String
    public var devices: [RightKitShareTrustDevice]

    private enum Keys: String, CodingKey { case defaultState, devices }

    public init(from decoder: Decoder) throws {
        let c = try? decoder.container(keyedBy: Keys.self)
        defaultState = RightKitShareTrustDevice.known((try? c?.decode(String.self, forKey: .defaultState)) ?? nil)
        devices = ((try? c?.decode([Lossy<RightKitShareTrustDevice>].self, forKey: .devices)) ?? nil)?
            .compactMap(\.value) ?? []
    }
}

public struct RightKitShareTrustDevice: Decodable, Equatable, Sendable {
    public var fingerprint: String
    public var label: String
    public var alias: String
    public var state: String
    public var present: Bool
    public var proof: String?
    public var refused: Int

    private enum Keys: String, CodingKey { case fingerprint, label, alias, state, present, proof, refused }

    public static func known(_ state: String?) -> String {
        state == "allow" || state == "deny" ? state! : "ask"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        fingerprint = try c.decode(String.self, forKey: .fingerprint)
        label = (try? c.decode(String.self, forKey: .label)) ?? ""
        alias = (try? c.decode(String.self, forKey: .alias)) ?? ""
        state = Self.known(try? c.decode(String.self, forKey: .state))
        present = (try? c.decode(Bool.self, forKey: .present)) ?? false
        proof = try? c.decode(String.self, forKey: .proof)
        refused = (try? c.decode(Int.self, forKey: .refused)) ?? 0
    }
}

public struct RightKitShareIncomingFile: Decodable, Equatable, Sendable {
    public let name: String
    public let size: Int64
}

public struct RightKitShareIncoming: Decodable, Equatable, Sendable {
    public let id: String
    public let from: String
    public let fileCount: Int
    public let totalBytes: Int64
    public let isMessage: Bool
    public let preview: String?
    public let files: [RightKitShareIncomingFile]?
    public let verified: Bool?
}

public struct RightKitShareTransfer: Decodable, Equatable, Sendable {
    public let id: String
    public let direction: String
    public let peer: String
    public let state: String
    public let totalBytes: Int64
    public let doneBytes: Int64
    public let filesTotal: Int
    public let filesDone: Int
    public let current: String?
    public let savedTo: String?
    public let savedFiles: [String]?
    public let error: String?
    public let message: String?
    public let clipboard: Bool?
    public let retryable: Bool?

    public var isOpen: Bool { state == "active" || state == "waiting" }
    public var isQueued: Bool { state == "queued" }
}

public struct RightKitShareNotice: Decodable, Equatable, Sendable {
    public let id: Int
    public let text: String
}

public struct RightKitShareChatActivity: Decodable, Equatable, Sendable {
    public var sentMs: Double
    public var receivedMs: Double
    public var lastOutcome: String?

    public var latest: Date? {
        let ms = max(sentMs, receivedMs)
        return ms > 0 ? Date(timeIntervalSince1970: ms / 1000) : nil
    }

    public var lastWasSent: Bool { sentMs >= receivedMs }
}

public struct RightKitShareChatLink: Decodable, Equatable, Sendable {
    public var device: String
    public var ssh: String?
    public var chats: Int?
    public var error: String?
    public var lastOkMs: Double?
    public var lastErrorMs: Double?
}

public struct RightKitShareChat: Decodable, Equatable, Sendable {
    public var activity: RightKitShareChatActivity?
    public var enabled: Bool?
    public var links: [RightKitShareChatLink]?
}

public struct RightKitShareState: Decodable, Equatable, Sendable {
    public var running: Bool
    public var error: String?
    public var alias: String?
    public var saveDir: String?
    public var devices: [RightKitShareDevice]
    public var incoming: [RightKitShareIncoming]
    public var transfers: [RightKitShareTransfer]
    public var sendRequests: [String: String]?
    public var warnings: [String]?
    public var localNetwork: String?
    public var notice: RightKitShareNotice?
    public var scanning: Bool?
    public var updatedAt: Double
    public var chat: RightKitShareChat?
    public var trust: RightKitShareTrust?
}
