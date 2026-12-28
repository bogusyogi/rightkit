import Foundation
import RightKitApprovals
import RightKitPresentation

public enum Harness: Sendable, Hashable, Codable {
    case claude, codex, muse
    case other(String)

    public init(kind: String) {
        let name = kind.lowercased()
        switch name {
        case "claude": self = .claude
        case "codex": self = .codex
        case "muse": self = .muse
        default: self = .other(name)
        }
    }
}

extension Harness {
    /// The harness's own name. A kind this build does not know is shown with its first letter raised.
    public var displayName: String {
        switch self {
        case .claude: "Claude"
        case .codex: "Codex"
        case .muse: "Muse"
        case .other(let kind): String(kind.prefix(1)).uppercased() + String(kind.dropFirst())
        }
    }
}

public enum Platform: String, Sendable, Codable {
    case mac = "Mac", windows = "Dell", server = "Server"

    public init(wire: String) {
        switch wire.lowercased() {
        case "mac", "macos", "darwin": self = .mac
        case "windows", "dell", "win32": self = .windows
        default: self = .server
        }
    }

    public init(from decoder: Decoder) throws {
        let word = (try? decoder.singleValueContainer().decode(String.self)) ?? ""
        self.init(wire: word)
    }

    public var hasDesktopSections: Bool { self != .server }
}

public struct Peer: Identifiable, Sendable, Hashable, Codable {
    public let id: String
    public var name: String
    public var platform: Platform
    public var online: Bool
    public var alias: String? = nil

    public init(id: String, name: String, platform: Platform, online: Bool, alias: String? = nil) {
        self.id = id
        self.name = name
        self.platform = platform
        self.online = online
        self.alias = alias
    }
}

extension Peer {
    /// The name to show where space is short: the alias, else the name of the first of `knownHosts` whose key the
    /// computer's name contains (keys in lower case), else its own name without `.local`, a Windows domain or hyphens.
    public func shortName(knownHosts: KeyValuePairs<String, String>) -> String {
        if let alias = alias?.trimmingCharacters(in: .whitespacesAndNewlines), !alias.isEmpty { return alias }
        let raw = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let lower = raw.lowercased()
        if let known = knownHosts.first(where: { lower.contains($0.key) }) { return known.value }
        var base = raw
        if lower.hasSuffix(".local") { base = String(raw.dropLast(6)) }
        if platform == .windows {
            return base.split(separator: ".").first.map(String.init) ?? base
        }
        return base.replacingOccurrences(of: "-", with: " ")
    }
}

public struct ChatSummary: Identifiable, Sendable, Hashable {
    public let id: String
    public var peer: Peer
    public var title: String
    public var harness: Harness
    public var lastActivity: Date
    public var busy: Bool
    public var account: String? = nil

    public init(
        id: String, peer: Peer, title: String, harness: Harness, lastActivity: Date, busy: Bool,
        account: String? = nil
    ) {
        self.id = id
        self.peer = peer
        self.title = title
        self.harness = harness
        self.lastActivity = lastActivity
        self.busy = busy
        self.account = account
    }
}

public struct ChatMessage: Identifiable, Sendable, Hashable {
    public let id: String
    public var fromMe: Bool
    public var text: String
    public var date: Date
    public var tsMs: UInt64? = nil

    public init(id: String, fromMe: Bool, text: String, date: Date, tsMs: UInt64? = nil) {
        self.id = id
        self.fromMe = fromMe
        self.text = text
        self.date = date
        self.tsMs = tsMs
    }
}

public struct ChatPage: Sendable {
    public var turns: [ChatMessage]
    public var truncated = false
    public var incremental = false
    public var gap = false

    public init(turns: [ChatMessage], truncated: Bool = false, incremental: Bool = false, gap: Bool = false) {
        self.turns = turns
        self.truncated = truncated
        self.incremental = incremental
        self.gap = gap
    }
}

public enum SendReceipt: String, Sendable {
    case delivered, sent, queued, held, refused, unsupported, unknown

    public var didNotArrive: Bool { self == .refused || self == .unsupported }

    /// The wire word with its first letter raised.
    public var displayName: String { rawValue.capitalized }
}

public struct PairingStep: Sendable, Hashable, Identifiable {
    public let id: String
    public var hostName: String
    public var fingerprint: String
    public var joined = false

    public init(id: String, hostName: String, fingerprint: String, joined: Bool = false) {
        self.id = id
        self.hostName = hostName
        self.fingerprint = fingerprint
        self.joined = joined
    }
}

public typealias Computer = Peer

public struct AdminChallenge: Sendable, Equatable {
    public let nonce: String
    public let expiresMs: UInt64
    public let computerDevice: String
    public let phoneDevice: String

    public init(nonce: String, expiresMs: UInt64, computerDevice: String, phoneDevice: String) {
        self.nonce = nonce
        self.expiresMs = expiresMs
        self.computerDevice = computerDevice
        self.phoneDevice = phoneDevice
    }
}

public struct AdminSignature: Sendable, Equatable {
    public let sig: String
    public let nonce: String
    public let keyID: String

    public init(sig: String, nonce: String, keyID: String) {
        self.sig = sig
        self.nonce = nonce
        self.keyID = keyID
    }
}

public struct AdminRequest: Identifiable, Sendable, Hashable {
    public let id: String
    public let machine: String
    public let command: String
    public let folder: String?
    public let reason: String
    public let agent: String
    public let commandHash: String
    public let expires: Date
    public let triesLeft: Int
    public let lastError: String?

    public init(
        id: String, machine: String, command: String, folder: String?, reason: String, agent: String,
        commandHash: String, expires: Date, triesLeft: Int, lastError: String?
    ) {
        self.id = id
        self.machine = machine
        self.command = command
        self.folder = folder
        self.reason = reason
        self.agent = agent
        self.commandHash = commandHash
        self.expires = expires
        self.triesLeft = triesLeft
        self.lastError = lastError
    }
}

public struct AdminQueue: Sendable, Equatable {
    public var needsPassword: Bool
    public var requests: [AdminRequest]
    public var confirms: [ChatConfirmRequest]
    public var approvals: [StructuredApproval]

    public init(
        needsPassword: Bool, requests: [AdminRequest], confirms: [ChatConfirmRequest] = [],
        approvals: [StructuredApproval] = []
    ) {
        self.needsPassword = needsPassword
        self.requests = requests
        self.confirms = confirms
        self.approvals = approvals
    }

    public var waitingCount: Int { requests.count + confirms.count + approvals.count }
}

public enum AdminProgress: Sendable, Equatable {
    case pending(triesLeft: Int, lastError: String?)
    case running
    case finished(exitCode: Int?, timedOut: Bool)
    case failed(code: String, message: String)
    case declined, expired
}

public struct ReceivedItem: Identifiable, Sendable, Hashable, Codable {
    public enum Kind: String, Sendable, Codable { case text, image, file }

    public let id: String
    public let kind: Kind
    public let name: String
    public let mime: String
    public let size: UInt64
    public let sender: String
    public let created: Date
    public let expires: Date

    public init(
        id: String, kind: Kind, name: String, mime: String, size: UInt64, sender: String,
        created: Date, expires: Date
    ) {
        self.id = id
        self.kind = kind
        self.name = name
        self.mime = mime
        self.size = size
        self.sender = sender
        self.created = created
        self.expires = expires
    }
}

public struct ReceivedEntry: Identifiable, Hashable, Sendable {
    public let item: ReceivedItem
    public let file: URL
    public let text: String?
    public var id: String { item.id }

    public init(item: ReceivedItem, file: URL, text: String?) {
        self.item = item
        self.file = file
        self.text = text
    }
}

public struct ClaudeAccountUsage: Decodable, Sendable, Hashable, Identifiable {
    public struct Limit: Decodable, Sendable, Hashable {
        public let label: String?
        public let usedPercent: Double?

        public init(label: String?, usedPercent: Double?) {
            self.label = label
            self.usedPercent = usedPercent
        }

        enum CodingKeys: String, CodingKey {
            case label
            case usedPercent = "used_percent"
        }
    }

    public let id: String
    public let label: String
    public let limits: [Limit]
    public let ageSeconds: Int?

    enum CodingKeys: String, CodingKey {
        case id, label, limits
        case ageSeconds = "age_seconds"
    }
}

extension ClaudeAccountUsage {
    /// The account's readable limits on one line, with the reading's age in whole minutes.
    public func line(noReading: String, age: (_ minutes: Int) -> String) -> String {
        let read = limits.compactMap { limit -> (name: String, usedPercent: Double)? in
            guard let name = limit.label, let used = limit.usedPercent else { return nil }
            return (name, used)
        }
        return ValueFormat.limitsLine(
            label, limits: read, noReading: noReading, ageSuffix: ageSeconds.map { age($0 / 60) })
    }
}

/// Where one send's time went: `inCalls` is the sum of the serial chunk calls (retries included in their call), `total` runs
/// from the first chunk to the computer's end answer.
public struct SendTiming: Sendable, Equatable {
    public var chunkCalls = 0
    public var chunkBytes: UInt64 = 0
    public var inCalls: Duration = .zero
    public var total: Duration = .zero

    public init() {}
}

public struct SentFiles: Sendable, Equatable {
    public let timing: SendTiming?
    public let count: Int
    public let folder: String?
    public let sample: [String]

    public init(count: Int, folder: String?, sample: [String], timing: SendTiming? = nil) {
        self.timing = timing
        self.count = count
        self.folder = folder
        self.sample = sample
    }
}

public struct SpotTakeover: Identifiable, Sendable, Equatable {
    public let id: String
    public let label: String
    public let app: String

    public init(id: String, label: String, app: String) {
        self.id = id
        self.label = label
        self.app = app
    }
}

public enum SpotEvent: Sendable {
    case tap(x: Double, y: Double)
    case text(String)
    case key(String)

    var wire: [String: Any] {
        switch self {
        case .tap(let x, let y): ["type": "tap", "x": x, "y": y]
        case .text(let text): ["type": "text", "text": text]
        case .key(let key): ["type": "key", "key": key]
        }
    }
}

/// A failed call. `code` and `retryable` come from the computer's answer or from the mesh; `message` is shown as it is.
public struct ChatError: Error, LocalizedError, Sendable {
    public let code: String
    public let message: String
    public let retryable: Bool

    public init(code: String, message: String, retryable: Bool) {
        self.code = code
        self.message = message
        self.retryable = retryable
    }

    public var errorDescription: String? { message }
}

public extension Data {
    mutating func wipe() {
        withUnsafeMutableBytes { raw in
            if let base = raw.baseAddress, raw.count > 0 { _ = memset_s(base, raw.count, 0, raw.count) }
        }
        removeAll(keepingCapacity: false)
    }
}
