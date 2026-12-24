import Foundation

/// The grant the owner picks for one approval. The raw wire word is part of the protocol.
public enum ApprovalGrant: Sendable, Equatable, CaseIterable {
    case once
    case conversation
    case alwaysHere

    public var wire: String {
        switch self {
        case .once: "once"
        case .conversation: "conversation"
        case .alwaysHere: "always_here"
        }
    }
}

/// How risky an operation is. Scope-wide grants are refused for every class but `.ordinary`.
public enum ApprovalClass: Sendable, Equatable {
    case ordinary
    case publication
    case destruction
    case spend
    case running

    public var refusesScopeWide: Bool { self != .ordinary }

    /// The grants the owner may give, in the order they are offered.
    public var grants: [ApprovalGrant] { refusesScopeWide ? [.once] : ApprovalGrant.allCases }

    public static func of(_ operation: StructuredOperation?) -> ApprovalClass {
        guard let operation else { return .destruction }
        let words = ([operation.action] + operation.params.map(\.name)).joined(separator: " ").lowercased()
        let tokens = Set(words.split(whereSeparator: { !$0.isLetter }).map(String.init))
        if !tokens.isDisjoint(with: ["pay", "payment", "spend", "purchase", "buy", "transfer", "mandate", "amount", "charge", "refund"]) { return .spend }
        if !tokens.isDisjoint(with: ["delete", "destroy", "remove", "erase", "wipe", "purge", "revoke", "drop"]) { return .destruction }
        if !tokens.isDisjoint(with: ["run", "exec", "execute", "shell", "command", "terminal"]) { return .running }
        if !tokens.isDisjoint(with: ["send", "publish", "post", "tweet", "share", "reply", "email", "mail", "submit", "release"]) { return .publication }
        return .ordinary
    }
}

/// A structured operation as the computer canonicalised it: the JSON the owner is asked to approve.
public struct StructuredOperation: Sendable, Hashable {
    public struct Attachment: Sendable, Hashable {
        public let ref: String
        public let name: String
        public let mime: String
        public let size: Int
        public let sha256: String

        public init(ref: String, name: String, mime: String, size: Int, sha256: String) {
            self.ref = ref
            self.name = name
            self.mime = mime
            self.size = size
            self.sha256 = sha256
        }

        /// The start of the digest, as much as an approval screen shows.
        public var shortDigest: String { String(sha256.prefix(16)) + "..." }
    }

    public let app: String
    public let action: String
    public let targetComputer: String
    public let destination: String?
    public let params: [(name: String, value: String)]
    public let attachment: Attachment?

    public init?(canonical: String) {
        guard let data = canonical.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let app = object["app"] as? String, let action = object["action"] as? String,
              let target = object["target"] as? [String: Any], let computer = target["computer"] as? String
        else { return nil }
        self.app = app
        self.action = action
        self.targetComputer = computer
        self.destination = object["destination"] as? String
        var rows: [(name: String, value: String)] = []
        if let params = object["params"] as? [String: Any] {
            for name in params.keys.sorted() { rows.append((name, Self.text(params[name]))) }
        }
        self.params = rows
        if let a = object["attachment"] as? [String: Any],
           let ref = a["ref"] as? String, let name = a["name"] as? String, let mime = a["mime"] as? String,
           let size = a["size"] as? Int, let sha = a["sha256"] as? String {
            self.attachment = Attachment(ref: ref, name: name, mime: mime, size: size, sha256: sha)
        } else {
            self.attachment = nil
        }
    }

    private static func text(_ value: Any?) -> String {
        if let string = value as? String { return string }
        if let number = value as? NSNumber {
            return CFGetTypeID(number) == CFBooleanGetTypeID() ? (number.boolValue ? "true" : "false") : number.stringValue
        }
        return ""
    }

    public static func == (a: StructuredOperation, b: StructuredOperation) -> Bool {
        a.app == b.app && a.action == b.action && a.targetComputer == b.targetComputer
            && a.destination == b.destination && a.attachment == b.attachment
            && a.params.map(\.name) == b.params.map(\.name) && a.params.map(\.value) == b.params.map(\.value)
    }

    public func hash(into hasher: inout Hasher) {
        hasher.combine(app)
        hasher.combine(action)
        hasher.combine(targetComputer)
    }
}

/// One structured approval waiting on a computer, with the digests that bind it.
public struct StructuredApproval: Identifiable, Sendable, Hashable {
    public let id: String
    public let requestID: String
    public let requester: String
    public let computerDevice: String
    public let operation: String
    public let operationHash: String
    public let requestedMs: UInt64
    public let expires: Date
    public let payloadHash: String

    public init(
        id: String, requestID: String, requester: String, computerDevice: String, operation: String,
        operationHash: String, requestedMs: UInt64, expires: Date, payloadHash: String
    ) {
        self.id = id
        self.requestID = requestID
        self.requester = requester
        self.computerDevice = computerDevice
        self.operation = operation
        self.operationHash = operationHash
        self.requestedMs = requestedMs
        self.expires = expires
        self.payloadHash = payloadHash
    }

    public var fields: StructuredOperation? { StructuredOperation(canonical: operation) }
}

/// A row of the computer's `approvals.pending` reply.
public struct StructuredApprovalRow: Decodable, Sendable {
    public let id: String
    public let requestId: String
    public let requester: String
    public let operation: String
    public let operationHash: String
    public let requestedMs: UInt64
    public let expiresMs: UInt64
    public let payloadHash: String
}

/// A chat request the owner is asked to confirm, with the payload hash the computer signed.
public struct ChatConfirmRequest: Identifiable, Sendable, Hashable {
    public let id: String
    public let messageID: String
    public let senderName: String
    public let senderDeviceID: String
    public let senderRole: String
    public let chat: String
    public let summary: String
    public let requestedMs: UInt64
    public let expires: Date
    public let payloadHash: String

    public init(
        id: String, messageID: String, senderName: String, senderDeviceID: String, senderRole: String,
        chat: String, summary: String, requestedMs: UInt64, expires: Date, payloadHash: String
    ) {
        self.id = id
        self.messageID = messageID
        self.senderName = senderName
        self.senderDeviceID = senderDeviceID
        self.senderRole = senderRole
        self.chat = chat
        self.summary = summary
        self.requestedMs = requestedMs
        self.expires = expires
        self.payloadHash = payloadHash
    }
}

extension ChatConfirmRequest {
    /// The sender as `name (role)`. A guest's role reads `guest`, which a name that already ends in it gives up.
    public func senderLabel(guest: String) -> String {
        let suffix = " (\(guest))"
        let name = senderName.hasSuffix(suffix) ? String(senderName.dropLast(suffix.count)) : senderName
        return "\(name) (\(senderRole == "guest" ? guest : senderRole))"
    }
}

/// A row of the computer's chat confirm reply.
public struct ChatConfirmRow: Decodable, Sendable {
    public let id: String
    public let messageId: String
    public let senderName: String
    public let senderDeviceId: String
    public let senderRole: String
    public let chat: String
    public let summary: String
    public let requestedMs: UInt64
    public let expiresMs: UInt64
    public let payloadHash: String
}

/// The mandate limit the computer reports when a payment would go over it.
public struct MandateExceeded: Sendable, Equatable {
    public enum Limit: String, Sendable { case perAct = "per_act", cumulative }

    public let limit: Limit
    public let requested: String
    public let perActLimit: String
    public let cumulativeLimit: String
    public let used: String
    public let period: String
    public let currency: String
    public let payee: String
    public let executor: String

    public static let action = "mandate.exceeded"

    public init?(_ operation: StructuredOperation?) {
        guard let operation, operation.action == Self.action else { return nil }
        func value(_ name: String) -> String { operation.params.first { $0.name == name }?.value ?? "" }
        limit = Limit(rawValue: value("limit_kind")) ?? .perAct
        requested = value("requested")
        perActLimit = value("per_act_limit")
        cumulativeLimit = value("cumulative_limit")
        used = value("used")
        period = value("period")
        currency = value("currency")
        payee = operation.destination ?? value("payee")
        executor = value("executor")
    }
}

extension MandateExceeded {
    public enum Field: Sendable, Equatable {
        case payee, requested, perActLimit, used, executor
        case cumulativeLimit(period: String)
    }

    /// What the owner is shown, in order, without the empty fields. An amount is the reported number and its currency.
    public var rows: [(field: Field, value: String)] {
        let all: [(field: Field, value: String)] = [
            (.payee, payee), (.requested, amount(requested)), (.perActLimit, amount(perActLimit)),
            (.cumulativeLimit(period: period), amount(cumulativeLimit)), (.used, amount(used)), (.executor, executor),
        ]
        return all.filter { !$0.value.isEmpty }
    }

    private func amount(_ minor: String) -> String {
        minor.isEmpty || currency.isEmpty ? minor : "\(minor) \(currency)"
    }
}
