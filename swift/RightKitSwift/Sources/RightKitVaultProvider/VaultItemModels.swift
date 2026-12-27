import Foundation

/// High-level vault item categories surfaced to Apple vault screens.
public enum VaultItemKind: String, Codable, Equatable, Hashable, CaseIterable, Sendable {
    case login
    case passkey
    case card
    case address
    case note
}

/// Non-secret vault item summary displayed in lists and search results.
/// Never carries a plaintext password, card number, security code, private key, or TOTP seed.
public struct VaultItemSummary: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let kind: VaultItemKind
    public let title: String
    public let subtitle: String
    public let origins: [String]
    public let rpID: String?
    public let cardholder: String?
    public let cardLastFour: String?
    public let addressID: String?
    public let addressLines: [String]
    public let passkeyFillable: Bool?
    public let totpURI: String?

    public init(id: String, kind: VaultItemKind, title: String, subtitle: String,
                origins: [String] = [], rpID: String? = nil, cardholder: String? = nil,
                cardLastFour: String? = nil, addressID: String? = nil, addressLines: [String] = [],
                passkeyFillable: Bool? = nil, totpURI: String? = nil) {
        self.id = id
        self.kind = kind
        self.title = title
        self.subtitle = subtitle
        self.origins = origins
        self.rpID = rpID
        self.cardholder = cardholder
        self.cardLastFour = cardLastFour
        self.addressID = addressID
        self.addressLines = addressLines
        self.passkeyFillable = passkeyFillable
        self.totpURI = totpURI
    }

    public static func login(_ record: PasswordIdentityRecord, totpURI: String? = nil) -> VaultItemSummary {
        VaultItemSummary(
            id: record.recordID,
            kind: .login,
            title: record.title,
            subtitle: record.user,
            origins: record.origins,
            totpURI: totpURI
        )
    }

    public static func passkey(_ record: PasskeyIdentityRecord) -> VaultItemSummary {
        VaultItemSummary(
            id: record.recordID,
            kind: .passkey,
            title: record.rpID,
            subtitle: record.userName.isEmpty ? record.userDisplayName : record.userName,
            rpID: record.rpID,
            passkeyFillable: record.fillable
        )
    }

    public static func card(_ summary: CardSummary) -> VaultItemSummary {
        VaultItemSummary(
            id: summary.recordID,
            kind: .card,
            title: summary.title,
            subtitle: summary.lastFour.isEmpty ? summary.cardholder : "•••• \(summary.lastFour)",
            cardholder: summary.cardholder,
            cardLastFour: summary.lastFour
        )
    }

    public static func address(_ summary: AddressSummary) -> VaultItemSummary {
        VaultItemSummary(
            id: "\(summary.recordID)#\(summary.addressID)",
            kind: .address,
            title: summary.title,
            subtitle: summary.lines.first ?? "",
            addressID: summary.addressID,
            addressLines: summary.lines
        )
    }

    /// Underlying vault record identifier (strips synthetic `#addressID` suffix when present).
    public var recordID: String {
        if let hash = id.firstIndex(of: "#") { return String(id[..<hash]) }
        return id
    }
}

/// Editable draft for creating or editing a login item in the host app.
public struct VaultLoginDraft: Equatable, Sendable {
    public var recordID: String?
    public var title: String
    public var username: String
    public var password: String
    public var origin: String
    public var totpURI: String

    public init(recordID: String? = nil, title: String = "", username: String = "",
                password: String = "", origin: String = "", totpURI: String = "") {
        self.recordID = recordID
        self.title = title
        self.username = username
        self.password = password
        self.origin = origin
        self.totpURI = totpURI
    }

    /// Normalized HTTPS origin, or nil when invalid.
    public var normalizedOrigin: String? {
        let trimmed = origin.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if trimmed.lowercased().hasPrefix("https://") {
            return ServiceOrigin.normalize(trimmed)
        }
        return ServiceOrigin.normalize("https://\(trimmed)")
    }

    public var isValidForSave: Bool {
        !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !username.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !password.isEmpty
            && normalizedOrigin != nil
    }
}

/// Host-app passkey creation draft (strictly executed in the host app via `VaultWriter`, never in the extension).
public struct VaultPasskeyDraft: Equatable, Sendable {
    public var rpID: String
    public var userName: String
    public var userHandle: Data
    public var clientDataHash: Data
    public var supportedAlgorithms: [Int]

    public init(rpID: String, userName: String, userHandle: Data = Data(),
                clientDataHash: Data = Data(), supportedAlgorithms: [Int] = [-7]) {
        self.rpID = rpID
        self.userName = userName
        self.userHandle = userHandle
        self.clientDataHash = clientDataHash
        self.supportedAlgorithms = supportedAlgorithms
    }

    public var normalizedOrigin: PlatformVerifiedOrigin? {
        let host = rpID.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !host.isEmpty else { return nil }
        return PlatformVerifiedOrigin(platformReported: "https://\(host)")
    }

    public var isValid: Bool {
        normalizedOrigin != nil
            && !userName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (supportedAlgorithms.isEmpty || supportedAlgorithms.contains(-7))
    }
}

/// Search and filter logic shared across Apple vault views.
public enum VaultSearchEngine {
    public static func filter(_ items: [VaultItemSummary], query: String, kind: VaultItemKind?) -> [VaultItemSummary] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return items.filter { item in
            if let kind, item.kind != kind { return false }
            guard !needle.isEmpty else { return true }
            if item.title.lowercased().contains(needle) { return true }
            if item.subtitle.lowercased().contains(needle) { return true }
            if item.origins.contains(where: { $0.lowercased().contains(needle) }) { return true }
            if let rp = item.rpID, rp.lowercased().contains(needle) { return true }
            if let holder = item.cardholder, holder.lowercased().contains(needle) { return true }
            if let lastFour = item.cardLastFour, lastFour.contains(needle) { return true }
            if item.addressLines.contains(where: { $0.lowercased().contains(needle) }) { return true }
            return false
        }
    }
}

/// Coarse strength bands for UI meters without exposing raw secret contents.
public enum PasswordStrengthBand: Int, Comparable, Equatable, Sendable {
    case weak = 0
    case fair = 1
    case good = 2
    case strong = 3

    public static func < (lhs: PasswordStrengthBand, rhs: PasswordStrengthBand) -> Bool {
        lhs.rawValue < rhs.rawValue
    }

    public static func evaluate(_ password: String) -> PasswordStrengthBand {
        guard password.count >= 8 else { return .weak }
        var pool = 0
        if password.contains(where: { $0.isLowercase }) { pool += 26 }
        if password.contains(where: { $0.isUppercase }) { pool += 26 }
        if password.contains(where: { $0.isNumber }) { pool += 10 }
        if password.contains(where: { !$0.isLetter && !$0.isNumber }) { pool += 32 }
        guard pool > 0 else { return .weak }
        let bits = Double(password.count) * log2(Double(pool))
        if bits >= 80 && password.count >= 14 { return .strong }
        if bits >= 60 && password.count >= 12 { return .good }
        if bits >= 40 { return .fair }
        return .weak
    }
}

/// Optional adapter for full SQLite record-store update/delete mutations once Lane F exposes update/delete FFI.
/// Default ABI 5 supports create (`saveLogin`, `createPasskey`) and read (`identities`, `fillItems`, `passwordFill`,
/// `cardFill`, `addressFill`); update and delete plug into this seam without changing any view model or SwiftUI view.
public protocol VaultRecordMutationAdapter: Sendable {
    func updateLogin(_ draft: VaultLoginDraft, rootKey: Data) async throws
    func deleteItem(recordID: String, rootKey: Data) async throws
}
