#if canImport(CryptoKit) && canImport(Observation) && !os(watchOS)
import CryptoKit
import Foundation
import Observation

/// Canonical access-recovery code parsing and key derivation matching `crates/rightkit-vault-sync/src/recovery.rs`.
///
/// Format: `RPR1` + 26..=52 Crockford Base32 symbols (`0123456789ABCDEFGHJKMNPQRSTVWXYZ`).
/// Case, spaces, and hyphens are ignored; `O` maps to `0`, `I`/`L` map to `1`.
public enum RecoveryCodeError: Error, Equatable, Sendable {
    case tooLong
    case missingPrefix
    case symbolCountOutOfRange
    case invalidCharacter
    case invalidAccount
}

public struct DerivedRecoveryIdentity: Sendable {
    /// 64 lower-case hex characters (`HKDF-SHA256(ikm: canonical, info: "rightpass-recovery/1 lookup\0" || account)`).
    public let lookupHex: String
    /// Ed25519 signing key (`HKDF-SHA256(ikm: canonical, info: "rightpass-recovery/1 key\0" || account)`).
    public let signingKey: Curve25519.Signing.PrivateKey

    /// Ed25519 public verifier key as 64 lower-case hex characters.
    public var verifierHex: String {
        signingKey.publicKey.rawRepresentation.map { String(format: "%02x", $0) }.joined()
    }

    /// Signs `"rightpass-recovery/1 proof\0" || message` with the recovery Ed25519 key (128 lower-case hex chars).
    public func signProof(message: String) throws -> String {
        var payload = Data("rightpass-recovery/1 proof\0".utf8)
        payload.append(Data(message.utf8))
        let signature = try signingKey.signature(for: payload)
        return signature.map { String(format: "%02x", $0) }.joined()
    }
}

public enum RecoveryCodeParser {
    public static let prefix = "RPR1"
    public static let minSymbols = 26
    public static let maxSymbols = 52
    public static let maxCodeBytes = 128
    private static let alphabet = Set("0123456789ABCDEFGHJKMNPQRSTVWXYZ".utf8)

    public static func canonicalize(_ raw: String) throws -> String {
        guard raw.utf8.count <= maxCodeBytes else { throw RecoveryCodeError.tooLong }
        let cleaned = raw
            .filter { !$0.isWhitespace && $0 != "-" }
            .uppercased()
        guard cleaned.hasPrefix(prefix) else { throw RecoveryCodeError.missingPrefix }
        let body = cleaned.dropFirst(prefix.count)
        guard body.count >= minSymbols && body.count <= maxSymbols else {
            throw RecoveryCodeError.symbolCountOutOfRange
        }
        var out = prefix
        out.reserveCapacity(prefix.count + body.count)
        for byte in body.utf8 {
            let mapped: UInt8
            switch byte {
            case 0x4F: mapped = 0x30 // O -> 0
            case 0x49, 0x4C: mapped = 0x31 // I, L -> 1
            default: mapped = byte
            }
            guard alphabet.contains(mapped) else { throw RecoveryCodeError.invalidCharacter }
            out.append(Character(UnicodeScalar(mapped)))
        }
        return out
    }

    public static func derive(code: String, account: String) throws -> DerivedRecoveryIdentity {
        let trimmedAccount = account.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedAccount.isEmpty, trimmedAccount.utf8.count <= 128 else {
            throw RecoveryCodeError.invalidAccount
        }
        let canonical = try canonicalize(code)
        let ikm = SymmetricKey(data: Data(canonical.utf8))

        var lookupInfo = Data("rightpass-recovery/1 lookup\0".utf8)
        lookupInfo.append(Data(trimmedAccount.utf8))
        let lookupKey = HKDF<SHA256>.deriveKey(
            inputKeyMaterial: ikm,
            salt: Data(),
            info: lookupInfo,
            outputByteCount: 32
        )
        let lookupBytes = lookupKey.withUnsafeBytes { Data($0) }
        let lookupHex = lookupBytes.map { String(format: "%02x", $0) }.joined()

        var seedInfo = Data("rightpass-recovery/1 key\0".utf8)
        seedInfo.append(Data(trimmedAccount.utf8))
        let seedKey = HKDF<SHA256>.deriveKey(
            inputKeyMaterial: ikm,
            salt: Data(),
            info: seedInfo,
            outputByteCount: 32
        )
        var seedBytes = seedKey.withUnsafeBytes { Data($0) }
        defer { seedBytes.resetBytes(in: 0..<seedBytes.count) }
        let signingKey = try Curve25519.Signing.PrivateKey(rawRepresentation: seedBytes)
        return DerivedRecoveryIdentity(lookupHex: lookupHex, signingKey: signingKey)
    }

    /// Generates a fresh 160-bit recovery code formatted in 4-character Crockford groups (`RPR1-XXXX-...`).
    public static func generateCode() -> String {
        let alphabet = Array("0123456789ABCDEFGHJKMNPQRSTVWXYZ")
        var raw = (0..<20).map { _ in UInt8.random(in: 0...255) }
        defer { for i in raw.indices { raw[i] = 0 } }
        var symbols: [Character] = []
        symbols.reserveCapacity(32)
        var buffer: UInt32 = 0
        var bits: UInt32 = 0
        for byte in raw {
            buffer = (buffer << 8) | UInt32(byte)
            bits += 8
            while bits >= 5 {
                bits -= 5
                let idx = Int((buffer >> bits) & 0x1f)
                symbols.append(alphabet[idx])
            }
        }
        var formatted = prefix
        for (i, ch) in symbols.enumerated() {
            if i % 4 == 0 { formatted.append("-") }
            formatted.append(ch)
        }
        return formatted
    }
}

public struct RecoveryChallengeResponse: Decodable, Equatable, Sendable {
    public let challenge: String
    public let audience: String
    public let expiresAt: Int64

    public init(challenge: String, audience: String, expiresAt: Int64) {
        self.challenge = challenge
        self.audience = audience
        self.expiresAt = expiresAt
    }
}

public struct RecoverySessionResponse: Decodable, Equatable, Sendable {
    public let token: String
    public let expiresAt: Int64
    public let scope: String

    public init(token: String, expiresAt: Int64, scope: String) {
        self.token = token
        self.expiresAt = expiresAt
        self.scope = scope
    }
}

public struct RecoveryBundleResponse: Decodable, Equatable, Sendable {
    public let meta: String
    public let generation: Int
    public let rosterCount: Int
    public let sealedVaultBase64: String?

    enum CodingKeys: String, CodingKey {
        case meta, generation
        case rosterCount = "roster_count"
        case sealedVaultBase64 = "sealed_vault_base64"
    }

    public init(meta: String, generation: Int, rosterCount: Int = 0, sealedVaultBase64: String? = nil) {
        self.meta = meta
        self.generation = generation
        self.rosterCount = rosterCount
        self.sealedVaultBase64 = sealedVaultBase64
    }
}

public struct VaultRecoveryResult: Equatable, Sendable {
    public let origin: URL
    public let accountID: String
    public let deviceID: String
    public let generation: Int
    public let newRecoveryCode: String
    public let sealedVault: Data?

    public init(origin: URL, accountID: String, deviceID: String, generation: Int,
                newRecoveryCode: String, sealedVault: Data? = nil) {
        self.origin = origin
        self.accountID = accountID
        self.deviceID = deviceID
        self.generation = generation
        self.newRecoveryCode = newRecoveryCode
        self.sealedVault = sealedVault
    }
}

public enum VaultRecoveryStep: Equatable, Sendable {
    case enterCredentials
    case requestingChallenge
    case verifyingProof
    case fetchingBundle
    case enrollingDevice
    case recovered(VaultRecoveryResult)
    case failed(String)
}

public enum VaultRecoveryTransportError: Error, Equatable, Sendable {
    case recoveryFailed
    case rateLimited(retryAfterSeconds: Int?)
    case httpStatus(Int, String)
    case network(String)
    case invalidResponse
}

/// Transport speaking `rightkit-sync-v2/1` `/v2/recovery/*` endpoints.
public protocol VaultRecoveryTransport: Sendable {
    func requestChallenge(origin: URL, account: String, lookupHex: String) async throws -> RecoveryChallengeResponse
    func openSession(origin: URL, account: String, lookupHex: String,
                     challenge: String, signatureHex: String) async throws -> RecoverySessionResponse
    func fetchBundle(origin: URL, recoveryToken: String) async throws -> RecoveryBundleResponse
    func enrollRecoveredDevice(origin: URL, recoveryToken: String, entryJSON: String,
                               statementJSON: String, newVerifierHex: String) async throws
}

public struct URLSessionVaultRecoveryTransport: VaultRecoveryTransport {
    private let session: URLSession

    public init(session: URLSession = .shared) {
        self.session = session
    }

    public func requestChallenge(origin: URL, account: String, lookupHex: String) async throws -> RecoveryChallengeResponse {
        let data = try await post(
            url: origin.appendingPathComponent("v2/recovery/challenge"),
            token: nil,
            body: ChallengeRequest(account: account, lookup: lookupHex)
        )
        guard let decoded = try? JSONDecoder().decode(RecoveryChallengeResponse.self, from: data) else {
            throw VaultRecoveryTransportError.invalidResponse
        }
        return decoded
    }

    public func openSession(origin: URL, account: String, lookupHex: String,
                            challenge: String, signatureHex: String) async throws -> RecoverySessionResponse {
        let data = try await post(
            url: origin.appendingPathComponent("v2/recovery/session"),
            token: nil,
            body: SessionRequest(account: account, lookup: lookupHex, challenge: challenge, signature: signatureHex)
        )
        guard let decoded = try? JSONDecoder().decode(RecoverySessionResponse.self, from: data) else {
            throw VaultRecoveryTransportError.invalidResponse
        }
        return decoded
    }

    public func fetchBundle(origin: URL, recoveryToken: String) async throws -> RecoveryBundleResponse {
        var request = URLRequest(url: origin.appendingPathComponent("v2/recovery/bundle"))
        request.httpMethod = "GET"
        request.setValue("Bearer \(recoveryToken)", forHTTPHeaderField: "Authorization")
        let data = try await send(request)
        guard let decoded = try? JSONDecoder().decode(RecoveryBundleResponse.self, from: data) else {
            throw VaultRecoveryTransportError.invalidResponse
        }
        return decoded
    }

    public func enrollRecoveredDevice(origin: URL, recoveryToken: String, entryJSON: String,
                                      statementJSON: String, newVerifierHex: String) async throws {
        _ = try await post(
            url: origin.appendingPathComponent("v2/recovery/enroll"),
            token: recoveryToken,
            body: EnrollRequest(entry: entryJSON, statement: statementJSON, newVerifier: newVerifierHex)
        )
    }

    private func post<Body: Encodable>(url: URL, token: String?, body: Body) async throws -> Data {
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        if let token {
            request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        }
        request.httpBody = try JSONEncoder().encode(body)
        return try await send(request)
    }

    private func send(_ request: URLRequest) async throws -> Data {
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw VaultRecoveryTransportError.network(error.localizedDescription)
        }
        guard let http = response as? HTTPURLResponse else {
            throw VaultRecoveryTransportError.invalidResponse
        }
        switch http.statusCode {
        case 200...299: return data
        case 401: throw VaultRecoveryTransportError.recoveryFailed
        case 429:
            let retry = http.value(forHTTPHeaderField: "Retry-After").flatMap(Int.init)
            throw VaultRecoveryTransportError.rateLimited(retryAfterSeconds: retry)
        default:
            let detail = String(data: data.prefix(256), encoding: .utf8) ?? "HTTP \(http.statusCode)"
            throw VaultRecoveryTransportError.httpStatus(http.statusCode, detail)
        }
    }
}

private struct ChallengeRequest: Encodable {
    let account: String
    let lookup: String
}

private struct SessionRequest: Encodable {
    let account: String
    let lookup: String
    let challenge: String
    let signature: String
}

private struct EnrollRequest: Encodable {
    let entry: String
    let statement: String
    let newVerifier: String
}

private struct RecoveryDeviceEntry: Encodable {
    let device_id: String
    let device_name: String
    let sign_key: String
    let enc_key: String
    let generation: Int
}

private struct RecoveryStatement: Encodable {
    let account: String
    let device_id: String
    let generation: Int
    let signature: String
}

/// Clean-device recovery view model executing the `/v2/recovery/*` challenge -> proof -> bundle -> enroll
/// flow and rotating to a fresh one-time recovery verifier upon completion.
@MainActor
@Observable
public final class VaultRecoveryViewModel {
    public var serverOriginInput: String = ""
    public var accountID: String = ""
    public var recoveryCodeInput: String = ""
    public var deviceName: String
    public var allowLoopbackHTTP: Bool
    public private(set) var step: VaultRecoveryStep = .enterCredentials

    @ObservationIgnored private let transport: VaultRecoveryTransport

    public init(
        deviceName: String = "iPhone",
        allowLoopbackHTTP: Bool = false,
        transport: VaultRecoveryTransport = URLSessionVaultRecoveryTransport()
    ) {
        self.deviceName = deviceName
        self.allowLoopbackHTTP = allowLoopbackHTTP
        self.transport = transport
    }

    public var canStartRecovery: Bool {
        SyncOriginPolicy.validate(serverOriginInput, allowLoopbackHTTP: allowLoopbackHTTP) != nil
            && !accountID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (try? RecoveryCodeParser.canonicalize(recoveryCodeInput)) != nil
            && !deviceName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// Runs the full clean-device recovery ceremony against `/v2/recovery/*`.
    @discardableResult
    public func startRecovery() async -> VaultRecoveryResult? {
        guard let origin = SyncOriginPolicy.validate(serverOriginInput, allowLoopbackHTTP: allowLoopbackHTTP) else {
            step = .failed("Enter a valid HTTPS sync server origin.")
            return nil
        }
        let account = accountID.trimmingCharacters(in: .whitespacesAndNewlines)
        let derived: DerivedRecoveryIdentity
        do {
            derived = try RecoveryCodeParser.derive(code: recoveryCodeInput, account: account)
        } catch {
            step = .failed("Check your Recovery Kit code (starts with RPR1) and account ID.")
            return nil
        }

        step = .requestingChallenge
        do {
            let challenge = try await transport.requestChallenge(origin: origin, account: account, lookupHex: derived.lookupHex)

            step = .verifyingProof
            let proofMessage = "\(challenge.audience)|\(challenge.challenge)"
            let signatureHex = try derived.signProof(message: proofMessage)
            let session = try await transport.openSession(
                origin: origin,
                account: account,
                lookupHex: derived.lookupHex,
                challenge: challenge.challenge,
                signatureHex: signatureHex
            )

            step = .fetchingBundle
            let bundle = try await transport.fetchBundle(origin: origin, recoveryToken: session.token)

            step = .enrollingDevice
            let deviceSignKey = Curve25519.Signing.PrivateKey()
            let deviceEncKey = Curve25519.KeyAgreement.PrivateKey()
            let deviceID = "ios-\(UUID().uuidString.lowercased().prefix(12))"
            let nextRecoveryCode = RecoveryCodeParser.generateCode()
            let nextDerived = try RecoveryCodeParser.derive(code: nextRecoveryCode, account: account)

            let entry = RecoveryDeviceEntry(
                device_id: deviceID,
                device_name: deviceName.trimmingCharacters(in: .whitespacesAndNewlines),
                sign_key: deviceSignKey.publicKey.rawRepresentation.map { String(format: "%02x", $0) }.joined(),
                enc_key: deviceEncKey.publicKey.rawRepresentation.map { String(format: "%02x", $0) }.joined(),
                generation: bundle.generation + 1
            )
            let entryData = try JSONEncoder().encode(entry)
            let entryJSON = String(decoding: entryData, as: UTF8.self)
            let statementSig = try derived.signProof(message: entryJSON)
            let statement = RecoveryStatement(
                account: account,
                device_id: deviceID,
                generation: bundle.generation + 1,
                signature: statementSig
            )
            let statementJSON = String(decoding: try JSONEncoder().encode(statement), as: UTF8.self)

            try await transport.enrollRecoveredDevice(
                origin: origin,
                recoveryToken: session.token,
                entryJSON: entryJSON,
                statementJSON: statementJSON,
                newVerifierHex: nextDerived.verifierHex
            )

            let result = VaultRecoveryResult(
                origin: origin,
                accountID: account,
                deviceID: deviceID,
                generation: bundle.generation + 1,
                newRecoveryCode: nextRecoveryCode,
                sealedVault: bundle.sealedVaultBase64.flatMap { Data(base64Encoded: $0) }
            )
            recoveryCodeInput = ""
            step = .recovered(result)
            return result
        } catch let error as VaultRecoveryTransportError {
            switch error {
            case .recoveryFailed:
                step = .failed("Recovery failed. Check your account ID and Recovery Kit code.")
            case .rateLimited(let seconds):
                if let seconds {
                    step = .failed("Too many recovery attempts. Wait \(seconds) seconds and try again.")
                } else {
                    step = .failed("Too many recovery attempts. Try again later.")
                }
            case .httpStatus(let code, let detail):
                step = .failed("Recovery server error (\(code)): \(detail)")
            case .network(let detail):
                step = .failed("Connection error: \(detail)")
            case .invalidResponse:
                step = .failed("Recovery server returned an unexpected response.")
            }
            return nil
        } catch {
            step = .failed("Recovery failed: \(error.localizedDescription)")
            return nil
        }
    }

    public func reset() {
        recoveryCodeInput = ""
        step = .enterCredentials
    }
}
#endif
