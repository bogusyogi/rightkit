#if canImport(CryptoKit)
import CryptoKit
import Foundation

/// RFC 6238 / RFC 4226 Time-Based One-Time Password (TOTP) configuration and code computation.
/// Keeps all TOTP parsing, Base32 decoding, and HMAC code derivation in RightKit (Rule 2.1).
public enum TOTPAlgorithm: String, Codable, Equatable, Hashable, CaseIterable, Sendable {
    case sha1 = "SHA1"
    case sha256 = "SHA256"
    case sha512 = "SHA512"

    public init?(uriValue: String) {
        switch uriValue.trimmingCharacters(in: .whitespacesAndNewlines).uppercased() {
        case "SHA1", "SHA-1": self = .sha1
        case "SHA256", "SHA-256": self = .sha256
        case "SHA512", "SHA-512": self = .sha512
        default: return nil
        }
    }
}

public enum TOTPError: Error, Equatable, Sendable {
    case invalidURI
    case invalidSecret
    case invalidDigits(Int)
    case invalidPeriod(Int)
    case unsupportedAlgorithm(String)
}

public struct TOTPConfiguration: Equatable, Hashable, Sendable {
    public let secret: Data
    public let issuer: String?
    public let account: String?
    public let algorithm: TOTPAlgorithm
    public let digits: Int
    public let period: Int

    public init(secret: Data, issuer: String? = nil, account: String? = nil,
                algorithm: TOTPAlgorithm = .sha1, digits: Int = 6, period: Int = 30) throws {
        guard !secret.isEmpty else { throw TOTPError.invalidSecret }
        guard digits == 6 || digits == 7 || digits == 8 else { throw TOTPError.invalidDigits(digits) }
        guard period >= 1 && period <= 300 else { throw TOTPError.invalidPeriod(period) }
        self.secret = secret
        self.issuer = issuer
        self.account = account
        self.algorithm = algorithm
        self.digits = digits
        self.period = period
    }

    /// Parses a standard `otpauth://totp/[label]?secret=...&issuer=...&algorithm=...&digits=...&period=...` URI
    /// or a raw Base32 secret string.
    public init(parsing input: String) throws {
        let trimmed = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw TOTPError.invalidSecret }
        if trimmed.lowercased().hasPrefix("otpauth://") {
            guard let components = URLComponents(string: trimmed),
                  components.scheme?.lowercased() == "otpauth",
                  components.host?.lowercased() == "totp" else {
                throw TOTPError.invalidURI
            }
            let queryItems = components.queryItems ?? []
            func queryValue(_ name: String) -> String? {
                queryItems.first(where: { $0.name.lowercased() == name })?.value
            }
            guard let rawSecret = queryValue("secret"), let secret = Base32.decode(rawSecret), !secret.isEmpty else {
                throw TOTPError.invalidSecret
            }
            let algorithm: TOTPAlgorithm
            if let algRaw = queryValue("algorithm"), !algRaw.isEmpty {
                guard let parsed = TOTPAlgorithm(uriValue: algRaw) else {
                    throw TOTPError.unsupportedAlgorithm(algRaw)
                }
                algorithm = parsed
            } else {
                algorithm = .sha1
            }
            let digits: Int
            if let digitsRaw = queryValue("digits"), !digitsRaw.isEmpty {
                guard let parsed = Int(digitsRaw) else { throw TOTPError.invalidURI }
                digits = parsed
            } else {
                digits = 6
            }
            let period: Int
            if let periodRaw = queryValue("period"), !periodRaw.isEmpty {
                guard let parsed = Int(periodRaw) else { throw TOTPError.invalidURI }
                period = parsed
            } else {
                period = 30
            }
            let rawLabel = components.path.hasPrefix("/") ? String(components.path.dropFirst()) : components.path
            var labelIssuer: String?
            var labelAccount: String?
            if let colon = rawLabel.firstIndex(of: ":") {
                labelIssuer = String(rawLabel[..<colon]).trimmingCharacters(in: .whitespacesAndNewlines)
                labelAccount = String(rawLabel[rawLabel.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
            } else if !rawLabel.isEmpty {
                labelAccount = rawLabel.trimmingCharacters(in: .whitespacesAndNewlines)
            }
            let issuer = queryValue("issuer")?.trimmingCharacters(in: .whitespacesAndNewlines) ?? labelIssuer
            try self.init(secret: secret, issuer: issuer, account: labelAccount,
                          algorithm: algorithm, digits: digits, period: period)
        } else {
            guard let secret = Base32.decode(trimmed), !secret.isEmpty else {
                throw TOTPError.invalidSecret
            }
            try self.init(secret: secret)
        }
    }
}

public struct TOTPReading: Equatable, Sendable {
    public let code: String
    public let remainingSeconds: Int
    public let period: Int

    public var progress: Double {
        guard period > 0 else { return 0 }
        return Double(remainingSeconds) / Double(period)
    }

    /// Formats a 6-digit code as `123 456` and an 8-digit code as `1234 5678` for display.
    public var formattedCode: String {
        guard code.count >= 6 else { return code }
        let mid = code.index(code.startIndex, offsetBy: code.count / 2)
        return "\(code[..<mid]) \(code[mid...])"
    }
}

public enum TOTPGenerator {
    /// Generates a TOTP code and remaining validity window for `date`.
    public static func generate(configuration: TOTPConfiguration, at date: Date = Date()) -> TOTPReading {
        let seconds = Int64(floor(date.timeIntervalSince1970))
        let period64 = Int64(configuration.period)
        let counter = seconds >= 0 ? UInt64(seconds / period64) : 0
        let elapsed = seconds >= 0 ? Int(seconds % period64) : 0
        let remaining = configuration.period - elapsed
        let code = hotp(secret: configuration.secret, counter: counter,
                        algorithm: configuration.algorithm, digits: configuration.digits)
        return TOTPReading(code: code, remainingSeconds: remaining, period: configuration.period)
    }

    /// `digits` comes from a `TOTPConfiguration`, which allows 6 to 8.
    static func hotp(secret: Data, counter: UInt64, algorithm: TOTPAlgorithm, digits: Int) -> String {
        var bigEndian = counter.bigEndian
        let counterData = Data(bytes: &bigEndian, count: MemoryLayout<UInt64>.size)
        let key = SymmetricKey(data: secret)
        let digest: [UInt8]
        switch algorithm {
        case .sha1:
            digest = Array(HMAC<Insecure.SHA1>.authenticationCode(for: counterData, using: key))
        case .sha256:
            digest = Array(HMAC<SHA256>.authenticationCode(for: counterData, using: key))
        case .sha512:
            digest = Array(HMAC<SHA512>.authenticationCode(for: counterData, using: key))
        }
        guard let last = digest.last else { return String(repeating: "0", count: digits) }
        let offset = Int(last & 0x0f)
        guard offset + 3 < digest.count else { return String(repeating: "0", count: digits) }
        let binary: UInt32 =
            ((UInt32(digest[offset]) & 0x7f) << 24)
            | (UInt32(digest[offset + 1]) << 16)
            | (UInt32(digest[offset + 2]) << 8)
            | UInt32(digest[offset + 3])
        var modulus: UInt32 = 1
        for _ in 0..<digits { modulus *= 10 }
        let value = binary % modulus
        let raw = String(value)
        if raw.count >= digits { return raw }
        return String(repeating: "0", count: digits - raw.count) + raw
    }
}

/// RFC 4648 Base32 decoder (case-insensitive, tolerates spaces, hyphens, and trailing `=` padding).
public enum Base32 {
    private static let table: [UInt8: UInt8] = {
        let alphabet = Array("ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".utf8)
        var map: [UInt8: UInt8] = [:]
        for (index, byte) in alphabet.enumerated() {
            map[byte] = UInt8(index)
        }
        return map
    }()

    public static func decode(_ text: String) -> Data? {
        var cleaned: [UInt8] = []
        cleaned.reserveCapacity(text.utf8.count)
        for byte in text.utf8 {
            if byte == 0x20 || byte == 0x09 || byte == 0x0A || byte == 0x0D || byte == 0x2D || byte == 0x3D {
                continue
            }
            let upper = (byte >= 0x61 && byte <= 0x7A) ? (byte - 0x20) : byte
            guard table[upper] != nil else { return nil }
            cleaned.append(upper)
        }
        guard !cleaned.isEmpty else { return nil }
        var out = Data()
        out.reserveCapacity((cleaned.count * 5) / 8)
        var buffer: UInt32 = 0
        var bits: Int = 0
        for byte in cleaned {
            guard let value = table[byte] else { return nil }
            buffer = (buffer << 5) | UInt32(value)
            bits += 5
            if bits >= 8 {
                bits -= 8
                out.append(UInt8((buffer >> bits) & 0xff))
            }
        }
        return out
    }
}
#endif
