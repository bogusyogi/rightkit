import Foundation

// The one https-origin parser of the credential providers. It accepts what the vault's strict web-origin parser
// (rightkit-password-vault, `WebOrigin::parse` with the default policy) accepts for an https origin, and refuses what that
// parser refuses: empty or over-long input (2048 bytes), whitespace, control characters and backslashes, a scheme other than
// https, user information, IP literals in any form, wildcards, bad ports (0, leading zeros, more than five digits), and host
// labels that are not lower-case LDH or are over 63 bytes or the host over 253. A punycode (`xn--`) label is accepted
// only when it passes the vault's checks (`IDNLabel`).
// One refusal is stricter than the vault: a raw non-ASCII host, which the vault would convert. The vault compares the exact
// origin again at fill time.

public enum ServiceOrigin {
    static let maximumLength = 2048
    static let maximumHostLength = 253
    static let maximumLabelLength = 63
    static let defaultPort = 443

    struct Parts: Equatable, Sendable {
        let host: String
        /// nil when the port is the default for https (443).
        let port: Int?
    }

    /// `https://host` or `https://host:port`, lower-case; nil for anything else. Path, query and fragment are dropped.
    public static func normalize(_ url: String) -> String? {
        guard let parts = parse(url) else { return nil }
        if let port = parts.port { return "https://\(parts.host):\(port)" }
        return "https://\(parts.host)"
    }

    static func parse(_ input: String) -> Parts? {
        let bytes = Array(input.utf8)
        guard !bytes.isEmpty, bytes.count <= maximumLength else { return nil }
        guard input.unicodeScalars.allSatisfy(isAllowedScalar) else { return nil }
        let scheme = Array("https://".utf8)
        guard bytes.count >= scheme.count,
              bytes.prefix(scheme.count).map(asciiLower).elementsEqual(scheme)
        else { return nil }

        // The authority ends at the first '/', '?' or '#'.
        let rest = Array(bytes.dropFirst(scheme.count))
        let authority = Array(rest.prefix(while: { $0 != 0x2F && $0 != 0x3F && $0 != 0x23 }))
        guard !authority.isEmpty, !authority.contains(0x40), authority.first != 0x5B else { return nil }

        var hostBytes = authority
        var portBytes: [UInt8]?
        if let colon = hostBytes.lastIndex(of: 0x3A) {
            portBytes = Array(hostBytes[(colon + 1)...])
            hostBytes = Array(hostBytes[..<colon])
        }
        var port: Int?
        if let portBytes {
            guard !portBytes.isEmpty, portBytes.count <= 5, portBytes.first != 0x30,
                  portBytes.allSatisfy({ (0x30...0x39).contains($0) }),
                  let value = Int(String(decoding: portBytes, as: UTF8.self)),
                  (1...65_535).contains(value)
            else { return nil }
            port = value == defaultPort ? nil : value
        }

        // One trailing dot is dropped, as the vault does.
        if hostBytes.last == 0x2E { hostBytes.removeLast() }
        guard !hostBytes.isEmpty, hostBytes.count <= maximumHostLength else { return nil }
        let labels = hostBytes.split(separator: 0x2E, omittingEmptySubsequences: false)
        // A last label that is all digits, or starts with 0x, is an address in some form: refused, never guessed at.
        if let last = labels.last, isNumericLabel(last) { return nil }

        var lowered: [UInt8] = []
        for label in labels {
            guard !label.isEmpty, label.count <= maximumLabelLength else { return nil }
            let text = label.map(asciiLower)
            guard text.allSatisfy(isLetterDigitOrHyphen), text.first != 0x2D, text.last != 0x2D else { return nil }
            // "--" in the third and fourth places is only for a valid punycode label.
            if text.count >= 4 && text[2] == 0x2D && text[3] == 0x2D {
                guard IDNLabel.isCanonical(text) else { return nil }
            }
            if !lowered.isEmpty { lowered.append(0x2E) }
            lowered.append(contentsOf: text)
        }
        return Parts(host: String(decoding: lowered, as: UTF8.self), port: port)
    }

    /// Control characters, whitespace and the backslash are refused, as the vault's parser refuses them.
    static func isAllowedScalar(_ scalar: Unicode.Scalar) -> Bool {
        scalar != "\\" && !scalar.properties.isWhitespace && scalar.properties.generalCategory != .control
    }

    static func isNumericLabel(_ label: ArraySlice<UInt8>) -> Bool {
        guard !label.isEmpty else { return false }
        if label.allSatisfy({ (0x30...0x39).contains($0) }) { return true }
        return label.prefix(2).map(asciiLower) == [0x30, 0x78]
    }

    static func isLetterDigitOrHyphen(_ byte: UInt8) -> Bool {
        (0x30...0x39).contains(byte) || (0x61...0x7A).contains(byte) || byte == 0x2D
    }

    static func asciiLower(_ byte: UInt8) -> UInt8 {
        (0x41...0x5A).contains(byte) ? byte + 0x20 : byte
    }
}
