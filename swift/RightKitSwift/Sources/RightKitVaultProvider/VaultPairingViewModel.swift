#if canImport(CryptoKit) && canImport(Observation) && !os(watchOS)
import CryptoKit
import Foundation
import Observation

/// Parsed pairing invitation obtained from scanning a hub QR code or pasting an invitation code.
public struct VaultPairingInvitation: Equatable, Sendable {
    public let origin: URL
    public let slot: String
    public let secret: String
    public let account: String

    public init(origin: URL, slot: String, secret: String, account: String) {
        self.origin = origin
        self.slot = slot
        self.secret = secret
        self.account = account
    }

    /// Parses a pairing QR payload or invitation code in any of the supported forms:
    /// - JSON: `{"origin":"https://...","slot":"<32-hex>","secret":"<32-hex>","account":"..."}`
    /// - URI:  `ward://pair?origin=...&slot=...&secret=...&account=...`
    /// - Compact code: `<32-hex-slot>:<32-hex-secret>@<origin>#<account>`
    public static func parse(_ raw: String, allowLoopbackHTTP: Bool = false) -> VaultPairingInvitation? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.utf8.count <= 4096 else { return nil }

        if trimmed.hasPrefix("{") {
            guard let data = trimmed.data(using: .utf8),
                  let json = try? JSONDecoder().decode(InvitationJSON.self, from: data) else { return nil }
            return build(origin: json.origin, slot: json.slot, secret: json.secret,
                         account: json.account, allowLoopbackHTTP: allowLoopbackHTTP)
        }

        if let components = URLComponents(string: trimmed),
           let scheme = components.scheme?.lowercased(),
           (scheme == "ward" || scheme == "rightpass" || scheme == "https"),
           let items = components.queryItems {
            func value(_ key: String) -> String? {
                items.first(where: { $0.name == key })?.value
            }
            guard let origin = value("origin"),
                  let slot = value("slot"),
                  let secret = value("secret"),
                  let account = value("account") else { return nil }
            return build(origin: origin, slot: slot, secret: secret,
                         account: account, allowLoopbackHTTP: allowLoopbackHTTP)
        }

        // Compact form: <slot>:<secret>@<origin>#<account>
        if let at = trimmed.firstIndex(of: "@") {
            let left = String(trimmed[..<at])
            let right = String(trimmed[trimmed.index(after: at)...])
            let creds = left.split(separator: ":", maxSplits: 1).map(String.init)
            let dest = right.split(separator: "#", maxSplits: 1).map(String.init)
            guard creds.count == 2, dest.count == 2 else { return nil }
            return build(origin: dest[0], slot: creds[0], secret: creds[1],
                         account: dest[1], allowLoopbackHTTP: allowLoopbackHTTP)
        }
        return nil
    }

    private static func build(origin: String, slot: String, secret: String,
                              account: String, allowLoopbackHTTP: Bool) -> VaultPairingInvitation? {
        guard let url = SyncOriginPolicy.validate(origin, allowLoopbackHTTP: allowLoopbackHTTP) else { return nil }
        let slotClean = slot.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let secretClean = secret.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let accountClean = account.trimmingCharacters(in: .whitespacesAndNewlines)
        guard isHex32(slotClean), isHex32(secretClean), !accountClean.isEmpty, accountClean.count <= 128 else {
            return nil
        }
        return VaultPairingInvitation(origin: url, slot: slotClean, secret: secretClean, account: accountClean)
    }

    private static func isHex32(_ text: String) -> Bool {
        guard text.utf8.count == 32 else { return false }
        return text.utf8.allSatisfy { ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x61 && $0 <= 0x66) }
    }
}

private struct InvitationJSON: Decodable {
    let origin: String
    let slot: String
    let secret: String
    let account: String
}

/// A mailbox message exchanged over `/v2/pair/{slot}/messages`.
public struct VaultPairingMessage: Codable, Equatable, Sendable {
    public let n: Int
    public let from: String
    public let kind: String
    public let body: String

    public init(n: Int, from: String, kind: String, body: String) {
        self.n = n
        self.from = from
        self.kind = kind
        self.body = body
    }
}

public struct VaultPairingPollResponse: Decodable, Equatable, Sendable {
    public let messages: [VaultPairingMessage]
    public let expiresAt: Int64?

    public init(messages: [VaultPairingMessage], expiresAt: Int64? = nil) {
        self.messages = messages
        self.expiresAt = expiresAt
    }
}

/// Completed pairing outcome returned when the approver delivers the enrolled account bundle.
public struct VaultPairedAccount: Equatable, Sendable {
    public let origin: URL
    public let accountID: String
    public let deviceID: String
    public let rootDeviceID: String
    public let approverDeviceID: String
    public let bearerToken: String
    public let sealedVault: Data?
    public let rootKey: Data?

    public init(origin: URL, accountID: String, deviceID: String, rootDeviceID: String,
                approverDeviceID: String, bearerToken: String, sealedVault: Data? = nil, rootKey: Data? = nil) {
        self.origin = origin
        self.accountID = accountID
        self.deviceID = deviceID
        self.rootDeviceID = rootDeviceID
        self.approverDeviceID = approverDeviceID
        self.bearerToken = bearerToken
        self.sealedVault = sealedVault
        self.rootKey = rootKey
    }
}

public enum VaultPairingStep: Equatable, Sendable {
    case enterInvitation
    case connecting
    case awaitingOffer
    case compareCode(expectedCode: String, remainingAttempts: Int)
    case completing
    case paired(VaultPairedAccount)
    case failed(String)
}

public enum VaultPairingError: Error, Equatable, Sendable {
    case invalidInvitation
    case expired
    case wrongSecret
    case tooManyWrongCodes
    case invalidOffer
    case timeout
    case network(String)
}

/// Transport over `rightkit-sync-v2/1` pairing mailbox endpoints (`/v2/pair/{slot}/messages`).
public protocol VaultPairingTransport: Sendable {
    func postMessage(invitation: VaultPairingInvitation, kind: String, body: String) async throws -> Int
    func pollMessages(invitation: VaultPairingInvitation, after: Int) async throws -> VaultPairingPollResponse
    func deleteSlot(invitation: VaultPairingInvitation) async throws
}

public struct URLSessionVaultPairingTransport: VaultPairingTransport {
    private let session: URLSession

    public init(session: URLSession = .shared) {
        self.session = session
    }

    public func postMessage(invitation: VaultPairingInvitation, kind: String, body: String) async throws -> Int {
        let url = invitation.origin.appendingPathComponent("v2/pair/\(invitation.slot)/messages")
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("Pair \(invitation.secret)", forHTTPHeaderField: "Authorization")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONEncoder().encode(PairPostBody(from: "new", kind: kind, body: body))
        let data = try await send(request)
        guard let decoded = try? JSONDecoder().decode(PairPostReply.self, from: data) else {
            throw VaultPairingError.network("unexpected pairing reply")
        }
        return decoded.n
    }

    public func pollMessages(invitation: VaultPairingInvitation, after: Int) async throws -> VaultPairingPollResponse {
        guard var components = URLComponents(
            url: invitation.origin.appendingPathComponent("v2/pair/\(invitation.slot)/messages"),
            resolvingAgainstBaseURL: false
        ) else {
            throw VaultPairingError.invalidInvitation
        }
        components.queryItems = [URLQueryItem(name: "after", value: String(after))]
        guard let url = components.url else { throw VaultPairingError.invalidInvitation }
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.setValue("Pair \(invitation.secret)", forHTTPHeaderField: "Authorization")
        let data = try await send(request)
        guard let decoded = try? JSONDecoder().decode(VaultPairingPollResponse.self, from: data) else {
            throw VaultPairingError.network("unexpected poll reply")
        }
        return decoded
    }

    public func deleteSlot(invitation: VaultPairingInvitation) async throws {
        let url = invitation.origin.appendingPathComponent("v2/pair/\(invitation.slot)")
        var request = URLRequest(url: url)
        request.httpMethod = "DELETE"
        request.setValue("Pair \(invitation.secret)", forHTTPHeaderField: "Authorization")
        _ = try await send(request)
    }

    private func send(_ request: URLRequest) async throws -> Data {
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw VaultPairingError.network(error.localizedDescription)
        }
        guard let http = response as? HTTPURLResponse else {
            throw VaultPairingError.network("invalid HTTP response")
        }
        switch http.statusCode {
        case 200...299: return data
        case 401: throw VaultPairingError.wrongSecret
        case 404, 410: throw VaultPairingError.expired
        default: throw VaultPairingError.network("HTTP \(http.statusCode)")
        }
    }
}

private struct PairPostBody: Encodable {
    let from: String
    let kind: String
    let body: String
}

private struct PairPostReply: Decodable {
    let n: Int
}

private struct PairRequestPayload: Encodable {
    let account: String
    let sign_key: String
    let enc_key: String
    let commit: String
    let device_name: String
}

private struct PairOfferPayload: Decodable {
    let approver: String
    let root: String
    let nonce_approver: [UInt8]
}

private struct PairRevealPayload: Encodable {
    let nonce_new: [UInt8]
}

private struct PairCountersignPayload: Encodable {
    let draft_hash: String
    let signature: String
}

private struct PairBundlePayload: Decodable {
    let device_id: String
    let bearer_token: String
    let sealed_vault_base64: String?
    let root_key_base64: String?
}

/// Shared pairing/enrolment view model speaking `rightkit-sync-v2/1` commit-reveal SAS pairing
/// with a strict 3-attempt verification budget (`maxWrongCodes = 3`).
@MainActor
@Observable
public final class VaultPairingViewModel {
    public static let maxWrongCodes = 3

    public var invitationInput: String = ""
    public var deviceName: String
    public var typedVerificationCode: String = ""
    public var allowLoopbackHTTP: Bool
    public private(set) var step: VaultPairingStep = .enterInvitation
    public private(set) var parsedInvitation: VaultPairingInvitation?

    @ObservationIgnored private let transport: VaultPairingTransport
    @ObservationIgnored private let pollIntervalNanoseconds: UInt64
    @ObservationIgnored private let maxPollAttempts: Int
    @ObservationIgnored private var signingKey: Curve25519.Signing.PrivateKey?
    @ObservationIgnored private var encryptionKey: Curve25519.KeyAgreement.PrivateKey?
    @ObservationIgnored private var nonceNew: Data?
    @ObservationIgnored private var offer: PairOfferPayload?
    @ObservationIgnored private var expectedCode: String?
    @ObservationIgnored private var wrongAttempts = 0
    @ObservationIgnored private var lastMessageSeq = 0
    @ObservationIgnored private var bufferedMessages: [VaultPairingMessage] = []

    public init(
        deviceName: String = "iPhone",
        allowLoopbackHTTP: Bool = false,
        transport: VaultPairingTransport = URLSessionVaultPairingTransport(),
        pollIntervalNanoseconds: UInt64 = 1_000_000_000,
        maxPollAttempts: Int = 60
    ) {
        self.deviceName = deviceName
        self.allowLoopbackHTTP = allowLoopbackHTTP
        self.transport = transport
        self.pollIntervalNanoseconds = pollIntervalNanoseconds
        self.maxPollAttempts = maxPollAttempts
    }

    public var canStartPairing: Bool {
        VaultPairingInvitation.parse(invitationInput, allowLoopbackHTTP: allowLoopbackHTTP) != nil
            && !deviceName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public var canConfirmCode: Bool {
        let digits = typedVerificationCode.filter(\.isNumber)
        return digits.count == 6
    }

    /// Populates the invitation from a scanned QR code string.
    public func applyScannedQR(_ payload: String) {
        invitationInput = payload
        parsedInvitation = VaultPairingInvitation.parse(payload, allowLoopbackHTTP: allowLoopbackHTTP)
    }

    /// Begins the commit-reveal pairing exchange (`request` -> poll `offer` -> `reveal` -> SAS code).
    public func startPairing() async {
        guard let invitation = VaultPairingInvitation.parse(invitationInput, allowLoopbackHTTP: allowLoopbackHTTP) else {
            step = .failed("Enter a valid pairing code or scan a Ward hub QR code.")
            return
        }
        parsedInvitation = invitation
        wrongAttempts = 0
        lastMessageSeq = 0
        bufferedMessages = []
        typedVerificationCode = ""
        step = .connecting

        let signKey = Curve25519.Signing.PrivateKey()
        let encKey = Curve25519.KeyAgreement.PrivateKey()
        let nonce = Data((0..<16).map { _ in UInt8.random(in: 0...255) })
        self.signingKey = signKey
        self.encryptionKey = encKey
        self.nonceNew = nonce

        let signHex = Self.hex(signKey.publicKey.rawRepresentation)
        let encHex = Self.hex(encKey.publicKey.rawRepresentation)
        var commitInput = Data("rightkit-vault-sync/pairing/1 commit\0".utf8)
        commitInput.append(signKey.publicKey.rawRepresentation)
        commitInput.append(encKey.publicKey.rawRepresentation)
        commitInput.append(nonce)
        let commitHex = Self.hex(Data(SHA256.hash(data: commitInput)))

        do {
            let reqBody = try Self.encodeJSON(PairRequestPayload(
                account: invitation.account,
                sign_key: signHex,
                enc_key: encHex,
                commit: commitHex,
                device_name: deviceName.trimmingCharacters(in: .whitespacesAndNewlines)
            ))
            _ = try await transport.postMessage(invitation: invitation, kind: "request", body: reqBody)
            step = .awaitingOffer

            let receivedOffer = try await waitForMessage(invitation: invitation, kind: "offer")
            guard let offerData = receivedOffer.body.data(using: .utf8),
                  let parsedOffer = try? JSONDecoder().decode(PairOfferPayload.self, from: offerData),
                  parsedOffer.nonce_approver.count == 16 else {
                throw VaultPairingError.invalidOffer
            }
            self.offer = parsedOffer

            let revealBody = try Self.encodeJSON(PairRevealPayload(nonce_new: Array(nonce)))
            _ = try await transport.postMessage(invitation: invitation, kind: "reveal", body: revealBody)

            let code = Self.deriveSASCode(
                signKey: signKey.publicKey.rawRepresentation,
                encKey: encKey.publicKey.rawRepresentation,
                nonceNew: nonce,
                nonceApprover: Data(parsedOffer.nonce_approver),
                account: invitation.account,
                approver: parsedOffer.approver,
                root: parsedOffer.root
            )
            self.expectedCode = code
            step = .compareCode(expectedCode: code, remainingAttempts: Self.maxWrongCodes)
        } catch let error as VaultPairingError {
            step = .failed(Self.describe(error))
        } catch {
            step = .failed("Pairing failed: \(error.localizedDescription)")
        }
    }

    /// Checks the human-verified 6-digit SAS code against the derived code (strict 3-attempt limit),
    /// countersigns the approver's roster draft, and completes enrolment with the delivered bundle.
    @discardableResult
    public func confirmVerificationCode() async -> VaultPairedAccount? {
        guard let invitation = parsedInvitation,
              let expected = expectedCode,
              let signKey = signingKey,
              let offer else {
            step = .failed("Pairing session is not active.")
            return nil
        }
        let digits = typedVerificationCode.filter(\.isNumber)
        guard digits.count == 6, Self.constantTimeEqual(Data(digits.utf8), Data(expected.utf8)) else {
            wrongAttempts += 1
            let remaining = Self.maxWrongCodes - wrongAttempts
            typedVerificationCode = ""
            if remaining <= 0 {
                try? await transport.deleteSlot(invitation: invitation)
                step = .failed("Too many wrong verification codes. Start pairing again from your hub.")
            } else {
                step = .compareCode(expectedCode: expected, remainingAttempts: remaining)
            }
            return nil
        }

        step = .completing
        do {
            let draftMsg = try await waitForMessage(invitation: invitation, kind: "draft")
            let draftDigest = Data(SHA256.hash(data: Data(draftMsg.body.utf8)))
            let signature = try signKey.signature(for: draftDigest)
            let counterBody = try Self.encodeJSON(PairCountersignPayload(
                draft_hash: Self.hex(draftDigest),
                signature: Self.hex(signature)
            ))
            _ = try await transport.postMessage(invitation: invitation, kind: "countersignature", body: counterBody)

            let bundleMsg = try await waitForMessage(invitation: invitation, kind: "bundle")
            guard let bundleData = bundleMsg.body.data(using: .utf8),
                  let bundle = try? JSONDecoder().decode(PairBundlePayload.self, from: bundleData) else {
                throw VaultPairingError.invalidOffer
            }
            try? await transport.deleteSlot(invitation: invitation)
            let paired = VaultPairedAccount(
                origin: invitation.origin,
                accountID: invitation.account,
                deviceID: bundle.device_id,
                rootDeviceID: offer.root,
                approverDeviceID: offer.approver,
                bearerToken: bundle.bearer_token,
                sealedVault: bundle.sealed_vault_base64.flatMap { Data(base64Encoded: $0) },
                rootKey: bundle.root_key_base64.flatMap { Data(base64Encoded: $0) }
            )
            step = .paired(paired)
            return paired
        } catch let error as VaultPairingError {
            step = .failed(Self.describe(error))
            return nil
        } catch {
            step = .failed("Pairing completion failed: \(error.localizedDescription)")
            return nil
        }
    }

    public func cancelPairing() async {
        if let invitation = parsedInvitation {
            try? await transport.deleteSlot(invitation: invitation)
        }
        reset()
    }

    public func reset() {
        invitationInput = ""
        typedVerificationCode = ""
        parsedInvitation = nil
        signingKey = nil
        encryptionKey = nil
        nonceNew = nil
        offer = nil
        expectedCode = nil
        wrongAttempts = 0
        lastMessageSeq = 0
        bufferedMessages = []
        step = .enterInvitation
    }

    /// Formats a 6-digit SAS code as `123 456`.
    public static func formatCode(_ code: String) -> String {
        guard code.count == 6 else { return code }
        let mid = code.index(code.startIndex, offsetBy: 3)
        return "\(code[..<mid]) \(code[mid...])"
    }

    /// Deterministic 6-digit Short Authentication String bound to keys, both nonces, account, approver, and root anchor.
    public static func deriveSASCode(signKey: Data, encKey: Data, nonceNew: Data, nonceApprover: Data,
                                     account: String, approver: String, root: String) -> String {
        var input = Data("rightkit-vault-sync/pairing/1 host\0".utf8)
        input.append(signKey)
        input.append(encKey)
        input.append(nonceNew)
        input.append(nonceApprover)
        input.append(Data(account.utf8))
        input.append(0)
        input.append(Data(approver.utf8))
        input.append(0)
        input.append(Data(root.utf8))
        let digest = Array(SHA256.hash(data: input))
        let raw = (UInt32(digest[0]) << 24)
            | (UInt32(digest[1]) << 16)
            | (UInt32(digest[2]) << 8)
            | UInt32(digest[3])
        return String(format: "%06u", raw % 1_000_000)
    }

    private func waitForMessage(invitation: VaultPairingInvitation, kind: String) async throws -> VaultPairingMessage {
        if let idx = bufferedMessages.firstIndex(where: { $0.kind == kind }) {
            return bufferedMessages.remove(at: idx)
        }
        for _ in 0..<maxPollAttempts {
            let reply = try await transport.pollMessages(invitation: invitation, after: lastMessageSeq)
            for message in reply.messages {
                if message.n > lastMessageSeq {
                    lastMessageSeq = message.n
                }
                if !bufferedMessages.contains(where: { $0.n == message.n }) {
                    bufferedMessages.append(message)
                }
            }
            if let idx = bufferedMessages.firstIndex(where: { $0.kind == kind }) {
                return bufferedMessages.remove(at: idx)
            }
            if pollIntervalNanoseconds > 0 {
                try await Task.sleep(nanoseconds: pollIntervalNanoseconds)
            }
        }
        throw VaultPairingError.timeout
    }

    private static func constantTimeEqual(_ lhs: Data, _ rhs: Data) -> Bool {
        guard lhs.count == rhs.count else { return false }
        var diff: UInt8 = 0
        for (a, b) in zip(lhs, rhs) { diff |= (a ^ b) }
        return diff == 0
    }

    private static func hex(_ data: Data) -> String {
        data.map { String(format: "%02x", $0) }.joined()
    }

    private static func encodeJSON<T: Encodable>(_ value: T) throws -> String {
        let data = try JSONEncoder().encode(value)
        guard let text = String(data: data, encoding: .utf8) else {
            throw VaultPairingError.network("failed to encode pairing payload")
        }
        return text
    }

    private static func describe(_ error: VaultPairingError) -> String {
        switch error {
        case .invalidInvitation: return "The pairing invitation is invalid."
        case .expired: return "This pairing invitation expired. Generate a new one on your hub."
        case .wrongSecret: return "The pairing secret was refused by the sync server."
        case .tooManyWrongCodes: return "Too many wrong verification codes. Start again."
        case .invalidOffer: return "The hub returned an invalid pairing message."
        case .timeout: return "Timed out waiting for the approving device."
        case .network(let detail): return "Connection error: \(detail)"
        }
    }
}
#endif
