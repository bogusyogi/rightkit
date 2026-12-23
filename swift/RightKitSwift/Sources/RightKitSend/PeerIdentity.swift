#if canImport(Network) && canImport(Security) && canImport(CryptoKit)
import Foundation
import Security

public enum PeerIdentityError: Error, Equatable, Sendable {
    case keychain(OSStatus)
    case certificate
}

/// This device's certificate and key for peer-to-peer send, kept in the keychain so its fingerprint stays the same.
public final class PeerIdentity: @unchecked Sendable {
    public let identity: SecIdentity
    /// Lowercase hex SHA-256 of the certificate's DER bytes.
    public let fingerprint: String

    private init(identity: SecIdentity) throws {
        var certificate: SecCertificate?
        let status = SecIdentityCopyCertificate(identity, &certificate)
        guard status == errSecSuccess, let certificate else { throw PeerIdentityError.keychain(status) }
        self.identity = identity
        fingerprint = PeerTransport.fingerprint(of: certificate)
    }

    /// The identity stored under `label`, created on first use (a self-signed P-256 certificate).
    public static func loadOrCreate(label: String) throws -> PeerIdentity {
        if let stored = try stored(label: label) { return try PeerIdentity(identity: stored) }
        try create(label: label)
        guard let created = try stored(label: label) else { throw PeerIdentityError.keychain(errSecItemNotFound) }
        return try PeerIdentity(identity: created)
    }

    private static func stored(label: String) throws -> SecIdentity? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassIdentity,
            kSecAttrLabel as String: label,
            kSecReturnRef as String: true,
        ]
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let item, CFGetTypeID(item) == SecIdentityGetTypeID() else {
            throw PeerIdentityError.keychain(status)
        }
        return (item as! SecIdentity)
    }

    private static func create(label: String) throws {
        let attributes: [String: Any] = [
            kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
            kSecAttrKeySizeInBits as String: 256,
            kSecPrivateKeyAttrs as String: [
                kSecAttrIsPermanent as String: true,
                kSecAttrApplicationTag as String: Data(label.utf8),
                kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            ] as [String: Any],
        ]
        var error: Unmanaged<CFError>?
        guard let key = SecKeyCreateRandomKey(attributes as CFDictionary, &error),
              let publicKey = SecKeyCopyPublicKey(key),
              let point = SecKeyCopyExternalRepresentation(publicKey, &error) as Data? else {
            throw PeerIdentityError.certificate
        }
        let body = toBeSigned(commonName: label, publicPoint: point)
        guard let signature = SecKeyCreateSignature(key, .ecdsaSignatureMessageX962SHA256, body as CFData, &error) as Data? else {
            throw PeerIdentityError.certificate
        }
        let der = sequence(body, signatureAlgorithm, bitString(signature))
        guard let certificate = SecCertificateCreateWithData(nil, der as CFData) else { throw PeerIdentityError.certificate }
        let add: [String: Any] = [
            kSecClass as String: kSecClassCertificate,
            kSecValueRef as String: certificate,
            kSecAttrLabel as String: label,
        ]
        let status = SecItemAdd(add as CFDictionary, nil)
        guard status == errSecSuccess else { throw PeerIdentityError.keychain(status) }
    }

    // DER for an X.509 v3 certificate (RFC 5280); Security has no certificate builder on iOS.
    private static var signatureAlgorithm: Data {
        sequence(tagged(0x06, Data([0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02])))
    }

    private static func toBeSigned(commonName: String, publicPoint: Data) -> Data {
        let version = tagged(0xA0, tagged(0x02, Data([0x02])))
        let serial = tagged(0x02, Data([0x01]) + Data((0..<15).map { _ in UInt8.random(in: .min ... .max) }))
        let name = sequence(tagged(0x31, sequence(tagged(0x06, Data([0x55, 0x04, 0x03])), tagged(0x0C, Data(commonName.utf8)))))
        let validity = sequence(tagged(0x17, Data("250101000000Z".utf8)), tagged(0x17, Data("491231235959Z".utf8)))
        let keyAlgorithm = sequence(
            tagged(0x06, Data([0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01])),
            tagged(0x06, Data([0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07]))
        )
        let basicConstraints = sequence(tagged(0x06, Data([0x55, 0x1D, 0x13])), tagged(0x04, sequence()))
        let extensions = tagged(0xA3, sequence(basicConstraints))
        return sequence(version, serial, signatureAlgorithm, name, validity, name,
                        sequence(keyAlgorithm, bitString(publicPoint)), extensions)
    }

    private static func sequence(_ parts: Data...) -> Data {
        tagged(0x30, parts.reduce(Data(), +))
    }

    private static func bitString(_ bytes: Data) -> Data {
        tagged(0x03, Data([0x00]) + bytes)
    }

    private static func tagged(_ tag: UInt8, _ content: Data) -> Data {
        var out = Data([tag])
        if content.count < 128 {
            out.append(UInt8(content.count))
        } else {
            var length = content.count
            var bytes: [UInt8] = []
            while length > 0 {
                bytes.insert(UInt8(length & 0xFF), at: 0)
                length >>= 8
            }
            out.append(0x80 | UInt8(bytes.count))
            out.append(contentsOf: bytes)
        }
        out.append(content)
        return out
    }
}
#endif
