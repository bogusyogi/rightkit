import Foundation

// What the vault copy lists for AutoFill (the JSON of the vault's identity listing) and how it becomes identity-store
// records. None of it is secret: no password and no private key is ever in these types.

/// How a saved origin is named to the system's identity store. `https://example.com` is the domain `example.com`; an
/// origin with a port keeps its whole URL so the port is not lost. `expectedURL` is the inverse, and is what the vault
/// compares with the saved origins exactly at fill time.
public struct ServiceIdentifierValue: Equatable, Hashable, Sendable {
    public enum Kind: Equatable, Hashable, Sendable { case domain, url }

    public let kind: Kind
    public let identifier: String

    public init(kind: Kind, identifier: String) {
        self.kind = kind
        self.identifier = identifier
    }

    /// From an origin the vault listed (`https://host` or `https://host:port`). A query, a fragment or anything
    /// `ServiceOrigin` refuses is nil.
    public init?(origin: String) {
        guard !origin.contains("?"), !origin.contains("#") else { return nil }
        guard let parts = ServiceOrigin.parse(origin) else { return nil }
        if let port = parts.port {
            self.init(kind: .url, identifier: "https://\(parts.host):\(port)")
        } else {
            self.init(kind: .domain, identifier: parts.host)
        }
    }

    /// The exact origin URL this identifier stands for.
    public var expectedURL: String {
        switch kind {
        case .domain: return "https://\(identifier)"
        case .url: return identifier
        }
    }
}

public struct PasswordIdentityRecord: Decodable, Equatable, Hashable, Sendable {
    public let recordID: String
    public let title: String
    public let user: String
    /// Normalised https origins the login is saved for.
    public let origins: [String]

    enum CodingKeys: String, CodingKey {
        case recordID = "record_id"
        case title, user, origins
    }

    public init(recordID: String, title: String, user: String, origins: [String]) {
        self.recordID = recordID
        self.title = title
        self.user = user
        self.origins = origins
    }
}

public struct PasskeyIdentityRecord: Decodable, Equatable, Hashable, Sendable {
    public let recordID: String
    public let rpID: String
    public let userName: String
    public let userDisplayName: String
    public let credentialID: Data
    public let userHandle: Data
    /// False for a device-bound credential: the vault copy cannot sign it, so it is not offered.
    public let fillable: Bool

    enum CodingKeys: String, CodingKey {
        case recordID = "record_id"
        case rpID = "rp_id"
        case userName = "user_name"
        case userDisplayName = "user_display_name"
        case credentialID = "credential_id"
        case userHandle = "user_handle"
        case fillable
    }

    public init(recordID: String, rpID: String, userName: String, userDisplayName: String,
                credentialID: Data, userHandle: Data, fillable: Bool) {
        self.recordID = recordID
        self.rpID = rpID
        self.userName = userName
        self.userDisplayName = userDisplayName
        self.credentialID = credentialID
        self.userHandle = userHandle
        self.fillable = fillable
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        recordID = try c.decode(String.self, forKey: .recordID)
        rpID = try c.decode(String.self, forKey: .rpID)
        userName = try c.decode(String.self, forKey: .userName)
        userDisplayName = try c.decode(String.self, forKey: .userDisplayName)
        fillable = try c.decode(Bool.self, forKey: .fillable)
        guard let id = Base64URL.decode(try c.decode(String.self, forKey: .credentialID)),
              let handle = Base64URL.decode(try c.decode(String.self, forKey: .userHandle))
        else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "not base64url"))
        }
        credentialID = id
        userHandle = handle
    }
}

public struct VaultIdentities: Decodable, Equatable, Sendable {
    public let version: Int
    public let passwords: [PasswordIdentityRecord]
    public let passkeys: [PasskeyIdentityRecord]
    /// Logins holding a one-time code seed. Absent from a listing made before there were any.
    public let oneTimeCodes: [PasswordIdentityRecord]

    enum CodingKeys: String, CodingKey {
        case version, passwords, passkeys
        case oneTimeCodes = "one_time_codes"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        version = try c.decode(Int.self, forKey: .version)
        passwords = try c.decode([PasswordIdentityRecord].self, forKey: .passwords)
        passkeys = try c.decode([PasskeyIdentityRecord].self, forKey: .passkeys)
        oneTimeCodes = try c.decodeIfPresent([PasswordIdentityRecord].self, forKey: .oneTimeCodes) ?? []
    }

    public init(version: Int, passwords: [PasswordIdentityRecord], passkeys: [PasskeyIdentityRecord],
                oneTimeCodes: [PasswordIdentityRecord] = []) {
        self.oneTimeCodes = oneTimeCodes
        self.version = version
        self.passwords = passwords
        self.passkeys = passkeys
    }

    /// The only listing version this build reads. A newer one is refused, not guessed at.
    public static let supportedVersion = 1

    public static func decode(_ json: Data) throws -> VaultIdentities {
        let listing = try JSONDecoder().decode(VaultIdentities.self, from: json)
        guard listing.version == supportedVersion else { throw ProviderError.failed("identity listing version") }
        return listing
    }
}

/// One entry of the system identity store, before it is turned into an `ASPasswordCredentialIdentity` or an
/// `ASPasskeyCredentialIdentity` (that mapping is in `ASIdentityStoreClient`).
public enum IdentityRecord: Equatable, Hashable, Sendable {
    case password(recordID: String, service: ServiceIdentifierValue, user: String)
    case passkey(recordID: String, rpID: String, userName: String, credentialID: Data, userHandle: Data)
    case oneTimeCode(recordID: String, service: ServiceIdentifierValue, label: String)

    /// The records AutoFill should offer for a listing: a password identity per saved origin, and a passkey identity per
    /// credential the vault copy can actually sign.
    public static func records(from listing: VaultIdentities) -> [IdentityRecord] {
        var out: [IdentityRecord] = []
        for login in listing.passwords {
            for origin in login.origins {
                guard let service = ServiceIdentifierValue(origin: origin) else { continue }
                out.append(.password(recordID: login.recordID, service: service, user: login.user))
            }
        }
        for key in listing.passkeys where key.fillable {
            out.append(.passkey(recordID: key.recordID, rpID: key.rpID, userName: key.userName,
                                credentialID: key.credentialID, userHandle: key.userHandle))
        }
        for login in listing.oneTimeCodes {
            for origin in login.origins {
                guard let service = ServiceIdentifierValue(origin: origin) else { continue }
                out.append(.oneTimeCode(recordID: login.recordID, service: service,
                                        label: login.user.isEmpty ? login.title : login.user))
            }
        }
        return out
    }
}
