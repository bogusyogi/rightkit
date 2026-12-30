import Foundation

// The card, address, chooser and generator answers of the vault-copy ABI (JSON, built by `rightkit-vault-provider`), and the
// reads that use them. Nothing here is stored.

/// A card's fill values (`rkvp_card_fill`). The number and the security code are held as Swift Strings, which cannot be wiped:
/// hand them to the system at once, keep no copy, and never log them. The description is redacted for that reason.
public struct CardFill: Decodable, Equatable, Sendable {
    public let cardholder: String
    public let number: String
    public let expiry: String
    /// nil when the card holds no security code.
    public let cvc: String?

    public init(cardholder: String, number: String, expiry: String, cvc: String?) {
        self.cardholder = cardholder
        self.number = number
        self.expiry = expiry
        self.cvc = cvc
    }
}

extension CardFill: CustomStringConvertible, CustomDebugStringConvertible {
    public var description: String { "CardFill(redacted)" }
    public var debugDescription: String { "CardFill(redacted)" }
}

/// One address of an item (`rkvp_address_fill`). No secret.
public struct AddressFill: Decodable, Equatable, Sendable {
    public let lines: [String]
    public let line1: String
    public let line2: String?
    public let city: String
    public let region: String
    public let postalCode: String
    public let country: String

    enum CodingKeys: String, CodingKey {
        case lines, line1, line2, city, region
        case postalCode = "postal_code"
        case country
    }

    public init(lines: [String], line1: String, line2: String?, city: String, region: String, postalCode: String,
                country: String) {
        self.lines = lines
        self.line1 = line1
        self.line2 = line2
        self.city = city
        self.region = region
        self.postalCode = postalCode
        self.country = country
    }
}

/// A card a chooser may offer (`rkvp_vault_fill_items`). The number and the security code are never listed.
public struct CardSummary: Decodable, Equatable, Hashable, Sendable {
    public let recordID: String
    public let title: String
    public let cardholder: String
    public let lastFour: String

    enum CodingKeys: String, CodingKey {
        case recordID = "record_id"
        case title, cardholder
        case lastFour = "last_four"
    }
}

/// An address a chooser may offer (`rkvp_vault_fill_items`).
public struct AddressSummary: Decodable, Equatable, Hashable, Sendable {
    public let recordID: String
    public let title: String
    public let addressID: String
    public let lines: [String]

    enum CodingKeys: String, CodingKey {
        case recordID = "record_id"
        case title
        case addressID = "address_id"
        case lines
    }
}

/// The cards and addresses a chooser may offer.
public struct FillItems: Decodable, Equatable, Sendable {
    public let cards: [CardSummary]
    public let addresses: [AddressSummary]
}

/// Options for a generated password (`rkvp_generate_password`). A member left nil is not sent, so the core's default applies.
public struct PasswordGenerationOptions: Encodable, Equatable, Sendable {
    public var length: Int?
    public var lower: Bool?
    public var upper: Bool?
    public var digits: Bool?
    public var symbols: Bool?
    public var exclude: String?
    public var allowedSymbols: String?
    public var avoidAmbiguous: Bool?
    public var minLower: Int?
    public var minUpper: Int?
    public var minDigits: Int?
    public var minSymbols: Int?

    public init(length: Int? = nil, lower: Bool? = nil, upper: Bool? = nil, digits: Bool? = nil, symbols: Bool? = nil,
                exclude: String? = nil, allowedSymbols: String? = nil, avoidAmbiguous: Bool? = nil,
                minLower: Int? = nil, minUpper: Int? = nil, minDigits: Int? = nil, minSymbols: Int? = nil) {
        self.length = length
        self.lower = lower
        self.upper = upper
        self.digits = digits
        self.symbols = symbols
        self.exclude = exclude
        self.allowedSymbols = allowedSymbols
        self.avoidAmbiguous = avoidAmbiguous
        self.minLower = minLower
        self.minUpper = minUpper
        self.minDigits = minDigits
        self.minSymbols = minSymbols
    }

    enum CodingKeys: String, CodingKey {
        case length, lower, upper, digits, symbols, exclude
        case allowedSymbols = "allowed_symbols"
        case avoidAmbiguous = "avoid_ambiguous"
        case minLower = "min_lower"
        case minUpper = "min_upper"
        case minDigits = "min_digits"
        case minSymbols = "min_symbols"
    }
}

/// A `VaultCopyLibrary` that also reads cards and addresses and generates passwords.
public protocol VaultCopyItemLibrary: VaultCopyLibrary {
    func fillItems(_ vault: Vault) throws -> Data
    func cardFill(_ vault: Vault, recordID: String) throws -> Data
    func addressFill(_ vault: Vault, recordID: String, addressID: String) throws -> Data
    func generatePassword(optionsJSON: String) throws -> Data
    /// One request of `rkvp_vault_items` over every item. The answer of `reveal` holds a secret.
    func vaultItems(path: String, key: Data, requestJSON: Data) throws -> Data
}

// At file scope: Swift refuses a type declared inside a generic context.
private struct GeneratedPassword: Decodable { let password: String }

public extension VaultCopyItemLibrary {
    /// A generated password from the core's generator. Nothing is stored. The returned String cannot be wiped; keep it no
    /// longer than the form that shows it.
    func generatePassword(_ options: PasswordGenerationOptions) throws -> String {
        try checkABI()
        guard let data = try? JSONEncoder().encode(options), let text = String(data: data, encoding: .utf8) else {
            throw ProviderError.failed("request is not JSON")
        }
        return try VaultCopyAnswer.decode(GeneratedPassword.self) { try generatePassword(optionsJSON: text) }.password
    }
}

public extension VaultCopyBackend where Library: VaultCopyItemLibrary {
    /// The cards and addresses a chooser may offer. The vault is opened after the person is verified, as for any read.
    func fillItems() async throws -> FillItems {
        try await withVault(reason: reasons.chooseFillItem) { vault in
            try VaultCopyAnswer.decode(FillItems.self) { try library.fillItems(vault) }
        }
    }

    /// One card's fill values. Reading the root key is the person's verification for this request.
    func cardFill(recordID: String) async throws -> CardFill {
        try VaultCopyAnswer.refuseNUL(recordID)
        return try await withVault(reason: reasons.fillCard) { vault in
            try VaultCopyAnswer.decode(CardFill.self) { try library.cardFill(vault, recordID: recordID) }
        }
    }

    /// One address of an item. No secret.
    func addressFill(recordID: String, addressID: String) async throws -> AddressFill {
        try VaultCopyAnswer.refuseNUL(recordID, addressID)
        return try await withVault(reason: reasons.fillAddress) { vault in
            try VaultCopyAnswer.decode(AddressFill.self) {
                try library.addressFill(vault, recordID: recordID, addressID: addressID)
            }
        }
    }
}
