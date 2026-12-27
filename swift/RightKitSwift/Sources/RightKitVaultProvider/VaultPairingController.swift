#if canImport(Observation) && !os(watchOS)
import Foundation
import Observation

public enum VaultPairingPhase: Equatable, Sendable {
    case idle
    case waitingForOffer(account: String, slot: String, deviceID: String)
    case awaitingCodeConfirmation(displayedCode: String, approver: String, rootDevice: String)
    case awaitingBundle(rootDevice: String)
    case completed(deviceID: String, rootDevice: String, generation: UInt64)
    case burned
    case failed(String)
}

public struct VaultPairingCompletion: Sendable {
    public let account: String
    public let deviceID: String
    public let rootDevice: String
    public let rosterSeq: UInt64
    public let generation: UInt64
    public let rootKey: Data
    public let headerJSON: Data
    public let syncSnapshotJSON: String

    public init(
        account: String,
        deviceID: String,
        rootDevice: String,
        rosterSeq: UInt64,
        generation: UInt64,
        rootKey: Data,
        headerJSON: Data,
        syncSnapshotJSON: String
    ) {
        self.account = account
        self.deviceID = deviceID
        self.rootDevice = rootDevice
        self.rosterSeq = rosterSeq
        self.generation = generation
        self.rootKey = rootKey
        self.headerJSON = headerJSON
        self.syncSnapshotJSON = syncSnapshotJSON
    }
}

/// Thin native pairing controller over `VaultSyncFFIBridge` (`rightkit-vault-sync`).
/// Performs only HTTPS relay transport and UI state transitions; all key generation, SAS
/// `pairing_code` + `host_binding` derivation, draft countersigning, signed roster replay, and
/// sealed `EnrollTranscript` bundle opening execute inside Rust.
///
/// Once `finishWithBundle` succeeds, the device is already enrolled on the account roster: a host
/// must treat a thrown `VaultSessionLockController.adoptEnrolledVault(sealedVault:rootKey:)` after
/// pairing as "retry adoption" rather than restarting pairing.
@available(iOS 17.0, macOS 14.0, *)
@MainActor
@Observable
public final class VaultPairingController {
    public private(set) var phase: VaultPairingPhase = .idle
    public private(set) var lastError: String?

    @ObservationIgnored private let bridge: any VaultSyncFFIBridge
    @ObservationIgnored private let transport: any VaultHTTPTransport
    @ObservationIgnored private let deviceKeys: any VaultDeviceKeyPersistence
    @ObservationIgnored private var handle: VaultPairingHandle?
    @ObservationIgnored private var serverOrigin: String?
    @ObservationIgnored private var slot: String?
    @ObservationIgnored private var pairSecret: String?
    @ObservationIgnored private var lastRelayN: UInt64 = 0

    public init(
        bridge: any VaultSyncFFIBridge,
        transport: any VaultHTTPTransport = URLSessionVaultHTTPTransport(),
        deviceKeys: any VaultDeviceKeyPersistence
    ) {
        self.bridge = bridge
        self.transport = transport
        self.deviceKeys = deviceKeys
    }

    deinit {
        if let active = handle {
            bridge.pairJoinClose(active)
        }
    }

    /// Cancels any active pairing session and closes/zeroizes its Rust FFI handle.
    public func cancel() {
        closeHandle()
        serverOrigin = nil
        slot = nil
        pairSecret = nil
        lastRelayN = 0
        lastError = nil
        phase = .idle
    }

    /// Starts pairing from a `RPI1~<account>~<slot>~<secret>` invitation and posts the Rust-built
    /// pairing request message to `/v2/pair/{slot}/messages`.
    public func begin(invitation: String, serverOrigin: String) async throws {
        try bridge.checkABI()
        let validatedOrigin = try VaultOriginPolicy.validatedOrigin(serverOrigin)
        closeHandle()
        lastError = nil
        lastRelayN = 0

        var beginReqData = try JSONSerialization.data(withJSONObject: ["invitation": invitation])
        defer { VaultSensitiveBytes.zeroize(&beginReqData) }
        let pairBegin = try bridge.pairJoinBegin(requestJSON: beginReqData)
        let newHandle = pairBegin.handle
        var replyData = pairBegin.responseJSON
        defer { VaultSensitiveBytes.zeroize(&replyData) }

        let decoded: PairBeginReply
        do {
            decoded = try JSONDecoder().decode(PairBeginReply.self, from: replyData)
        } catch {
            bridge.pairJoinClose(newHandle)
            throw ProviderError.refused("malformed pairing begin response")
        }

        handle = newHandle
        self.serverOrigin = validatedOrigin
        self.slot = decoded.slot
        self.pairSecret = decoded.invitationSecret

        if let secret = decoded.invitationSecret {
            do {
                try await postRelayMessage(
                    origin: validatedOrigin,
                    slot: decoded.slot,
                    secret: secret,
                    message: decoded.relayMessage
                )
            } catch {
                closeHandle()
                phase = .failed("Could not send pairing request.")
                lastError = "Could not send pairing request."
                throw error
            }
        }
        phase = .waitingForOffer(account: decoded.account, slot: decoded.slot, deviceID: decoded.deviceID)
    }

    /// Polls `/v2/pair/{slot}/messages` for the approver's `offer`, hands it to Rust to derive the
    /// SAS `pairing_code` and `reveal`, and posts the `reveal` message back to the relay.
    @discardableResult
    public func pollForOffer() async throws -> Bool {
        guard let origin = serverOrigin, let slot, let secret = pairSecret else {
            throw ProviderError.refused("pairing session is not active")
        }
        let messages = try await fetchRelayMessages(origin: origin, slot: slot, secret: secret, after: lastRelayN)
        guard let offerMsg = messages.first(where: { $0.from == "approver" && $0.kind == "offer" }) else {
            return false
        }
        lastRelayN = max(lastRelayN, offerMsg.n)
        try await receiveOffer(offerJSON: Data(offerMsg.body.utf8))
        return true
    }

    /// Consumes an approver offer JSON via Rust FFI and posts the Rust-built `reveal` message.
    public func receiveOffer(offerJSON: Data) async throws {
        guard let active = handle else {
            throw ProviderError.refused("pairing session is not active")
        }
        lastError = nil
        var replyData = try bridge.pairJoinReceiveOffer(active, offerJSON: offerJSON)
        defer { VaultSensitiveBytes.zeroize(&replyData) }
        let decoded = try JSONDecoder().decode(PairOfferReply.self, from: replyData)

        if let origin = serverOrigin, let slot, let secret = pairSecret {
            try await postRelayMessage(origin: origin, slot: slot, secret: secret, message: decoded.relayMessage)
        }
        phase = .awaitingCodeConfirmation(
            displayedCode: decoded.pairingCode,
            approver: decoded.approver,
            rootDevice: decoded.rootDevice
        )
    }

    /// Verifies the user-entered 6-digit SAS code read from the approving device via Rust FFI.
    /// Never pre-populates or auto-submits the local displayed code.
    public func confirmCode(userEnteredCode: String) throws {
        guard let active = handle else {
            throw ProviderError.refused("pairing session is not active")
        }
        lastError = nil
        do {
            var replyData = try bridge.pairJoinConfirmCode(active, code: userEnteredCode)
            defer { VaultSensitiveBytes.zeroize(&replyData) }
            let decoded = try JSONDecoder().decode(PairConfirmReply.self, from: replyData)
            guard decoded.confirmed else {
                throw ProviderError.refused("pairing code was not confirmed")
            }
            phase = .awaitingBundle(rootDevice: decoded.rootDevice)
        } catch let error as ProviderError {
            if case .refused(let message) = error {
                if message.contains("not verified") {
                    lastError = "That code does not match. Check the approving device and try again."
                } else if message.contains("passkey core refused") || message.contains("burned") || message.contains("denied") {
                    closeHandle()
                    phase = .burned
                    lastError = "Too many wrong codes. Start pairing again."
                } else {
                    lastError = "Could not verify the pairing code."
                }
            }
            throw error
        }
    }

    /// Polls the relay for the approver's `draft` enrollment entry, countersigns it via Rust FFI,
    /// posts the countersignature, then polls for `bundle` and opens the real sealed bundle.
    public func pollForDraftAndCountersign() async throws -> Bool {
        guard let active = handle, let origin = serverOrigin, let slot, let secret = pairSecret else {
            throw ProviderError.refused("pairing session is not active")
        }
        let messages = try await fetchRelayMessages(origin: origin, slot: slot, secret: secret, after: lastRelayN)
        guard let draftMsg = messages.first(where: { $0.from == "approver" && $0.kind == "draft" }) else {
            return false
        }
        lastRelayN = max(lastRelayN, draftMsg.n)
        var replyData = try bridge.pairJoinCountersign(active, draftJSON: Data(draftMsg.body.utf8))
        defer { VaultSensitiveBytes.zeroize(&replyData) }
        let decoded = try JSONDecoder().decode(PairCountersignReply.self, from: replyData)
        try await postRelayMessage(origin: origin, slot: slot, secret: secret, message: decoded.relayMessage)
        return true
    }

    /// Polls the relay for the approver's sealed `bundle` message and completes pairing.
    public func pollForBundleAndFinish() async throws -> VaultPairingCompletion? {
        guard let origin = serverOrigin, let slot, let secret = pairSecret else {
            throw ProviderError.refused("pairing session is not active")
        }
        let messages = try await fetchRelayMessages(origin: origin, slot: slot, secret: secret, after: lastRelayN)
        guard let bundleMsg = messages.first(where: { $0.from == "approver" && $0.kind == "bundle" }) else {
            return nil
        }
        lastRelayN = max(lastRelayN, bundleMsg.n)
        return try finishWithBundle(bundleJSON: Data(bundleMsg.body.utf8))
    }

    /// Countersigns a draft entry and opens a sealed `EnrollTranscript` bundle directly (for
    /// direct/pasted transport or tests), persisting the new device's private keys + sync snapshot.
    public func completeWithDraftAndBundle(draftJSON: Data, bundleJSON: Data) async throws -> VaultPairingCompletion {
        guard let active = handle else {
            throw ProviderError.refused("pairing session is not active")
        }
        var csData = try bridge.pairJoinCountersign(active, draftJSON: draftJSON)
        defer { VaultSensitiveBytes.zeroize(&csData) }
        let decodedCS = try JSONDecoder().decode(PairCountersignReply.self, from: csData)
        if let origin = serverOrigin, let slot, let secret = pairSecret {
            try await postRelayMessage(origin: origin, slot: slot, secret: secret, message: decodedCS.relayMessage)
        }
        return try finishWithBundle(bundleJSON: bundleJSON)
    }

    /// Verifies the signed roster and opens the sealed `EnrollTranscript` bundle via Rust FFI,
    /// persists the new device's private signing/encryption keys and initial sync snapshot, and
    /// closes the pairing handle.
    ///
    /// If `deviceKeys.saveDeviceState` throws, the pairing handle stays open so retrying with the
    /// identical bundle succeeds idempotently. Once `finishWithBundle` returns, the device is
    /// already enrolled: if the host's subsequent `VaultSessionLockController.adoptEnrolledVault`
    /// throws, the host must treat that error as "retry adoption" instead of restarting pairing.
    public func finishWithBundle(bundleJSON: Data) throws -> VaultPairingCompletion {
        guard let active = handle else {
            throw ProviderError.refused("pairing session is not active")
        }
        lastError = nil
        var finishData = try bridge.pairJoinFinish(active, bundleJSON: bundleJSON)
        defer { VaultSensitiveBytes.zeroize(&finishData) }

        let decoded = try JSONDecoder().decode(PairFinishReply.self, from: finishData)
        guard var rawRootKey = Data(base64Encoded: decoded.rootKeyB64), rawRootKey.count == 32,
              var rawSignSeed = Data(base64Encoded: decoded.deviceSignSeedB64), rawSignSeed.count == 32,
              var rawEncSeed = Data(base64Encoded: decoded.deviceEncSeedB64), rawEncSeed.count == 32
        else {
            throw ProviderError.refused("invalid key material returned by pairing FFI")
        }
        defer {
            VaultSensitiveBytes.zeroize(&rawRootKey)
            VaultSensitiveBytes.zeroize(&rawSignSeed)
            VaultSensitiveBytes.zeroize(&rawEncSeed)
        }

        // Persist the new device's private keys and verified initial sync snapshot before closing the
        // pairing handle. If persistence throws, the handle remains open so finishWithBundle can be retried.
        try deviceKeys.saveDeviceState(VaultPersistedDeviceState(
            account: decoded.account,
            deviceID: decoded.deviceID,
            rootDevice: decoded.rootDevice,
            signSeed: VaultSensitiveBytes.copyOwned(rawSignSeed),
            encSeed: VaultSensitiveBytes.copyOwned(rawEncSeed),
            syncSnapshotJSON: decoded.syncSnapshotJSON
        ))

        let headerData = try JSONEncoder().encode(decoded.headerJSON)
        let completion = VaultPairingCompletion(
            account: decoded.account,
            deviceID: decoded.deviceID,
            rootDevice: decoded.rootDevice,
            rosterSeq: decoded.rosterSeq,
            generation: decoded.generation,
            rootKey: VaultSensitiveBytes.copyOwned(rawRootKey),
            headerJSON: headerData,
            syncSnapshotJSON: decoded.syncSnapshotJSON
        )
        closeHandle()
        phase = .completed(deviceID: decoded.deviceID, rootDevice: decoded.rootDevice, generation: decoded.generation)
        return completion
    }

    // MARK: - Relay HTTP Transport Helpers

    private func postRelayMessage(
        origin: String,
        slot: String,
        secret: String,
        message: PairRelayMessage
    ) async throws {
        let body = try JSONEncoder().encode(message)
        let response = try await transport.send(
            VaultHTTPRequest(
                method: "POST",
                path: "/v2/pair/\(slot)/messages",
                authorization: "Pair \(secret)",
                body: body
            ),
            origin: origin
        )
        guard (200..<300).contains(response.statusCode) else {
            throw ProviderError.unavailable
        }
    }

    private func fetchRelayMessages(
        origin: String,
        slot: String,
        secret: String,
        after: UInt64
    ) async throws -> [RelayInboxMessage] {
        let response = try await transport.send(
            VaultHTTPRequest(
                method: "GET",
                path: "/v2/pair/\(slot)/messages?after=\(after)",
                authorization: "Pair \(secret)"
            ),
            origin: origin
        )
        guard (200..<300).contains(response.statusCode) else {
            throw ProviderError.unavailable
        }
        let decoded = try JSONDecoder().decode(RelayInboxReply.self, from: response.body)
        return decoded.messages
    }

    private func closeHandle() {
        if let active = handle {
            bridge.pairJoinClose(active)
            handle = nil
        }
    }
}

// MARK: - FFI & Relay Wire DTOs

private struct PairRelayMessage: Codable, Sendable {
    let from: String
    let kind: String
    let body: String
}

private struct PairBeginReply: Decodable {
    let account: String
    let slot: String
    let invitationSecret: String?
    let deviceID: String
    let relayMessage: PairRelayMessage

    enum CodingKeys: String, CodingKey {
        case account, slot
        case invitationSecret = "invitation_secret"
        case deviceID = "device_id"
        case relayMessage = "relay_message"
    }
}

private struct PairOfferReply: Decodable {
    let relayMessage: PairRelayMessage
    let pairingCode: String
    let approver: String
    let rootDevice: String

    enum CodingKeys: String, CodingKey {
        case relayMessage = "relay_message"
        case pairingCode = "pairing_code"
        case approver
        case rootDevice = "root_device"
    }
}

private struct PairConfirmReply: Decodable {
    let confirmed: Bool
    let rootDevice: String

    enum CodingKeys: String, CodingKey {
        case confirmed
        case rootDevice = "root_device"
    }
}

private struct PairCountersignReply: Decodable {
    let signatureHex: String
    let relayMessage: PairRelayMessage

    enum CodingKeys: String, CodingKey {
        case signatureHex = "signature_hex"
        case relayMessage = "relay_message"
    }
}

private struct PairFinishReply: Decodable {
    let account: String
    let deviceID: String
    let rootDevice: String
    let rosterSeq: UInt64
    let generation: UInt64
    let rootKeyB64: String
    let deviceSignSeedB64: String
    let deviceEncSeedB64: String
    let headerJSON: AnyCodableValue
    let syncSnapshotJSON: String

    enum CodingKeys: String, CodingKey {
        case account
        case deviceID = "device_id"
        case rootDevice = "root_device"
        case rosterSeq = "roster_seq"
        case generation
        case rootKeyB64 = "root_key_b64"
        case deviceSignSeedB64 = "device_sign_seed_b64"
        case deviceEncSeedB64 = "device_enc_seed_b64"
        case headerJSON = "header_json"
        case syncSnapshotJSON = "sync_snapshot_json"
    }
}

private struct RelayInboxReply: Decodable {
    let messages: [RelayInboxMessage]
}

private struct RelayInboxMessage: Decodable {
    let n: UInt64
    let from: String
    let kind: String
    let body: String
}

/// Minimal pass-through JSON container for opaque FFI JSON subtrees (`header_json`, `enroll_request`, etc.).
enum AnyCodableValue: Codable, Sendable {
    case null
    case bool(Bool)
    case int(Int64)
    case uint(UInt64)
    case double(Double)
    case string(String)
    case array([AnyCodableValue])
    case object([String: AnyCodableValue])

    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let b = try? container.decode(Bool.self) {
            self = .bool(b)
        } else if let u = try? container.decode(UInt64.self) {
            self = .uint(u)
        } else if let i = try? container.decode(Int64.self) {
            self = .int(i)
        } else if let d = try? container.decode(Double.self) {
            self = .double(d)
        } else if let s = try? container.decode(String.self) {
            self = .string(s)
        } else if let arr = try? container.decode([AnyCodableValue].self) {
            self = .array(arr)
        } else if let obj = try? container.decode([String: AnyCodableValue].self) {
            self = .object(obj)
        } else {
            throw DecodingError.dataCorruptedError(in: container, debugDescription: "Unsupported JSON value")
        }
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .null: try container.encodeNil()
        case .bool(let b): try container.encode(b)
        case .int(let i): try container.encode(i)
        case .uint(let u): try container.encode(u)
        case .double(let d): try container.encode(d)
        case .string(let s): try container.encode(s)
        case .array(let arr): try container.encode(arr)
        case .object(let obj): try container.encode(obj)
        }
    }
}
#endif
