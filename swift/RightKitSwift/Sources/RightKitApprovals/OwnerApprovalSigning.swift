#if os(macOS)
import CryptoKit
import Foundation
import LocalAuthentication
import RightKitCredentials
import RightKitEngineClient
import Security

public enum OwnerApprovalFailure: Error, Equatable, Sendable {
    case cancelled, unavailable
    /// The engine wants the owner's PIN before it enrols this key.
    case needsPin
}

/// The first line of each signed text. The verifying engine expects the same strings.
public struct OwnerApprovalDomains: Sendable {
    public let approval: String
    public let recover: String
    public let device: String
    public let bind: String
    public let endorse: String
    public let grant: String

    public init(approval: String, recover: String, device: String, bind: String, endorse: String, grant: String) {
        self.approval = approval
        self.recover = recover
        self.device = device
        self.bind = bind
        self.endorse = endorse
        self.grant = grant
    }
}

/// What the host fixes: names of the two keys, where they are kept, the signed domains and the engine.
public final class OwnerApprovalSetup: Sendable {
    let deviceId: String
    let keyFile: @Sendable () -> URL
    let checkDeviceId: String
    let checkKeyStorage: OwnerKey.Storage
    /// Owner check devices another computer may be endorsed with.
    let checkDevices: Set<String>
    let domains: OwnerApprovalDomains
    let recoverReason: @Sendable () -> String
    let call: @Sendable (String, Data) async throws -> Data
    private let creationFailed: @Sendable () -> Void
    private let failed = Locked(false)

    public init(
        deviceId: String, keyFile: @escaping @Sendable () -> URL, checkDeviceId: String,
        checkKeyStorage: OwnerKey.Storage, checkDevices: Set<String>, domains: OwnerApprovalDomains,
        recoverReason: @escaping @Sendable () -> String, creationFailed: @escaping @Sendable () -> Void,
        call: @escaping @Sendable (String, Data) async throws -> Data
    ) {
        self.deviceId = deviceId
        self.keyFile = keyFile
        self.checkDeviceId = checkDeviceId
        self.checkKeyStorage = checkKeyStorage
        self.checkDevices = checkDevices
        self.domains = domains
        self.recoverReason = recoverReason
        self.creationFailed = creationFailed
        self.call = call
    }

    var usable: Bool { !failed.withLock { $0 } }

    func noteCreationFailed() {
        failed.withLock { $0 = true }
        creationFailed()
    }
}

public struct ChatUnlockRequest: Equatable, Sendable {
    public let id: String
    public let digest: String
    public let client: String
    public let summary: String

    public init(id: String, digest: String, client: String, summary: String) {
        self.id = id
        self.digest = digest
        self.client = client
        self.summary = summary
    }
}

public struct OwnerTokenGrant: Sendable {
    public let admitterDeviceId: String
    public let pairingId: String
    public let secretHash: String
    public let canAdmit: Bool
    public let issuedAt: UInt64
    public let expiresAt: UInt64
    public let memberClass: String
    public let leaseExpiresAt: UInt64
    public let relay: String

    public init(
        admitterDeviceId: String, pairingId: String, secretHash: String, canAdmit: Bool, issuedAt: UInt64,
        expiresAt: UInt64, memberClass: String, leaseExpiresAt: UInt64, relay: String
    ) {
        self.admitterDeviceId = admitterDeviceId
        self.pairingId = pairingId
        self.secretHash = secretHash
        self.canAdmit = canAdmit
        self.issuedAt = issuedAt
        self.expiresAt = expiresAt
        self.memberClass = memberClass
        self.leaseExpiresAt = leaseExpiresAt
        self.relay = relay
    }
}

public struct OwnerEndorseBody: Sendable {
    public let deviceId: String
    public let publicKey: String
    public let checkDevice: String?
    public let checkKey: String?
    public let canAdmit: Bool
    public let at: UInt64

    public init(
        deviceId: String, publicKey: String, checkDevice: String?, checkKey: String?, canAdmit: Bool,
        at: UInt64
    ) {
        self.deviceId = deviceId
        self.publicKey = publicKey
        self.checkDevice = checkDevice
        self.checkKey = checkKey
        self.canAdmit = canAdmit
        self.at = at
    }
}

private struct Key {
    let owner: OwnerKey
    let context: LAContext
    let publicKey: Data
}

/// Signs the owner's answers with Touch ID: approvals, chat unlocks, device admissions, settings
/// changes, browser sign-ins and PIN recovery. The host adopts it once with its ``OwnerApprovalSetup``.
public protocol OwnerApprovalSigning: Sendable {
    static var setup: OwnerApprovalSetup { get }
}

extension OwnerApprovalSigning {
    public typealias Failure = OwnerApprovalFailure
    public typealias TokenGrant = OwnerTokenGrant
    public typealias EndorseBody = OwnerEndorseBody

    /// Whether this Mac can sign: false for good once a key could not be made or stored.
    public static var available: Bool { setup.usable && OwnerKey.isAvailable }

    private static func open(_ owner: OwnerKey, context: LAContext) throws -> Key {
        do {
            return Key(owner: owner, context: context, publicKey: try owner.publicKey(context: context))
        } catch OwnerKey.Failure.cancelled {
            throw OwnerApprovalFailure.cancelled
        } catch {
            setup.noteCreationFailed()
            throw OwnerApprovalFailure.unavailable
        }
    }

    private static func loadOrCreateOwnerCheck(context: LAContext) throws -> Key {
        try open(OwnerKey(storage: setup.checkKeyStorage, policy: .userPresence), context: context)
    }

    private static func loadOrCreate(context: LAContext) throws -> Key {
        try open(OwnerKey(fileURL: setup.keyFile()), context: context)
    }

    private static func message(kind: String, request: String, action: String, client: String,
                                keyId: String, nonce: String, issued: UInt64, expires: UInt64,
                                deviceId: String) -> Data {
        let text = "\(setup.domains.approval)\nkind:\(kind)\nrequest:\(request)\naction:\(action)\nclient:\(client)"
            + "\ndevice:\(deviceId)\nkey:\(keyId)\nnonce:\(nonce)\nissued:\(issued)\nexpires:\(expires)"
        return Data(text.utf8)
    }

    private static func sign(_ key: Key, kind: String, request: String,
                             action: String, client: String, deviceId: String,
                             nonce fixedNonce: String? = nil) throws -> [String: Any] {
        let keyId = OwnerKey.keyId(of: key.publicKey)
        var random = [UInt8](repeating: 0, count: 16)
        guard SecRandomCopyBytes(kSecRandomDefault, random.count, &random) == errSecSuccess
        else { throw OwnerApprovalFailure.unavailable }
        let nonce = fixedNonce ?? OwnerKey.hex(Data(random))
        let issued = UInt64(Date().timeIntervalSince1970)
        let expires = issued + 60
        let bytes = message(kind: kind, request: request, action: action, client: client,
                            keyId: keyId, nonce: nonce, issued: issued, expires: expires, deviceId: deviceId)
        let signature: Data
        do {
            signature = try key.owner.sign(bytes, context: key.context)
        } catch {
            throw OwnerApprovalFailure.cancelled
        }
        return ["keyId": keyId, "nonce": nonce, "issued": issued, "expires": expires,
                "signature": OwnerKey.hex(signature)]
    }

    public static func signRecover(challenge: String, client: String, repair: Bool, newPin: String) async throws -> [String: Any] {
        let context = LAContext()
        context.localizedReason = setup.recoverReason()
        let key = try loadOrCreate(context: context)
        let pinHash = newPin.isEmpty ? "" : ApprovalDigest.hex(SHA256.hash(data: Data(newPin.utf8)))
        let text = "\(setup.domains.recover)\nrepair:\(repair ? "true" : "false")\npin:\(pinHash)"
        let action = ApprovalDigest.hex(SHA256.hash(data: Data(text.utf8)))
        return try sign(key, kind: "recover", request: challenge, action: action, client: client,
                        deviceId: setup.deviceId)
    }

    private static func bindingFor(key: Key, publicKey: Data) async throws -> [String: Any]? {
        guard let raw = try? await setup.call("device.identity", Data("{}".utf8)),
              let object = (try? JSONSerialization.jsonObject(with: raw)) as? [String: Any],
              let deviceId = object["deviceId"] as? String,
              let deviceKey = object["endpointId"] as? String,
              deviceId.hasPrefix("dev_"), deviceKey.count == 64
        else { return nil }
        let text = "\(setup.domains.bind)\ndevice:\(deviceId)\nkey:\(deviceKey)\ncheck:\(setup.checkDeviceId):\(OwnerKey.hex(publicKey))\n"
        var binding = try sign(key, kind: "bind", request: "bind",
                               action: ApprovalDigest.hex(SHA256.hash(data: Data(text.utf8))),
                               client: "", deviceId: setup.checkDeviceId)
        binding["deviceId"] = deviceId
        binding["deviceKey"] = deviceKey
        return binding
    }

    public static func bindEnrolled(reason: String) async throws {
        guard SecureEnclave.isAvailable else { throw OwnerApprovalFailure.unavailable }
        let statusData = try? await setup.call("remote.owner.key.status", Data("{}".utf8))
        let status = statusData.flatMap { (try? JSONSerialization.jsonObject(with: $0)) as? [String: Any] }
        let context = LAContext()
        context.localizedReason = reason
        context.touchIDAuthenticationAllowableReuseDuration = 10
        let key = try loadOrCreateOwnerCheck(context: context)
        let publicKey = key.publicKey
        let id = OwnerKey.keyId(of: publicKey)
        let known = status?["keys"] as? [[String: Any]]
        guard let entry = (known ?? []).first(where: {
            $0["keyId"] as? String == id && $0["device"] as? String == setup.checkDeviceId
        }) else { throw OwnerApprovalFailure.unavailable }
        let bound = entry["bound"] as? Bool == true
        if bound { return }
        var params: [String: Any] = ["publicKey": OwnerKey.hex(publicKey), "device": setup.checkDeviceId]
        guard let binding = try await bindingFor(key: key, publicKey: publicKey) else { throw OwnerApprovalFailure.unavailable }
        params["binding"] = binding
        _ = try await setup.call(
            "remote.owner.key.bind.local", try JSONSerialization.data(withJSONObject: params))
    }

    private static func enrolledOwnerCheckKey(reason: String, pin: String?) async throws -> Key {
        let context = LAContext()
        context.localizedReason = reason
        context.touchIDAuthenticationAllowableReuseDuration = 10
        let key = try loadOrCreateOwnerCheck(context: context)
        let publicKey = key.publicKey
        let id = OwnerKey.keyId(of: publicKey)
        let status: Data? = try await setup.call("remote.owner.key.status", Data("{}".utf8))
        let known = status.flatMap { (try? JSONSerialization.jsonObject(with: $0)) as? [String: Any] }?["keys"] as? [[String: Any]]
        let entry = (known ?? []).first {
            $0["keyId"] as? String == id && $0["device"] as? String == setup.checkDeviceId
        }
        if entry == nil {
            let proof = try sign(key, kind: "enroll", request: "enroll", action: ApprovalDigest.hex(SHA256.hash(data: publicKey)),
                                 client: "", deviceId: setup.checkDeviceId)
            var params: [String: Any] = ["publicKey": OwnerKey.hex(publicKey), "device": setup.checkDeviceId, "proof": proof]
            if let binding = try await bindingFor(key: key, publicKey: publicKey) { params["binding"] = binding }
            if let pin, !pin.isEmpty { params["pin"] = pin }
            do {
                _ = try await setup.call(
                    "remote.owner.key.enrol.local", try JSONSerialization.data(withJSONObject: params))
            } catch let error as EngineError where error.code == "unlock_needs_auth" {
                throw OwnerApprovalFailure.needsPin
            }
        } else if entry?["bound"] as? Bool != true,
                  let binding = try await bindingFor(key: key, publicKey: publicKey) {
            let params: [String: Any] = ["publicKey": OwnerKey.hex(publicKey), "device": setup.checkDeviceId, "binding": binding]
            _ = try? await setup.call(
                "remote.owner.key.bind.local", try JSONSerialization.data(withJSONObject: params))
        }
        return key
    }

    public static func signDevice(op: String, challenge: String, client: String, reason: String,
                                  admit: [OwnerEndorseBody]? = nil,
                                  grants: [OwnerTokenGrant] = [],
                                  pin: String? = nil) async throws -> [String: Any] {
        let isJoin = op == "join"
        let isApprove = op.hasPrefix("approve:") && op.count == 8 + 32
            && op.dropFirst(8).allSatisfy { $0.isHexDigit }
        let isPushSet = op.hasPrefix("push.key:") && op.count == 9 + 64
            && op.dropFirst(9).allSatisfy { $0.isASCII && $0.isHexDigit && !$0.isUppercase }
        let isPushClear = op == "push.key.clear"
        guard isJoin || isApprove || isPushSet || isPushClear, challenge.count == 64,
              challenge.allSatisfy({ $0.isHexDigit }), !client.isEmpty,
              SecureEnclave.isAvailable
        else { throw OwnerApprovalFailure.unavailable }
        let key = try await enrolledOwnerCheckKey(reason: reason, pin: pin)
        let action: String
        if let admit {
            guard admit.count <= 32,
                  (isApprove && !admit.isEmpty && grants.isEmpty) || (isJoin && grants.count == 1)
            else { throw OwnerApprovalFailure.unavailable }
            var lines = ""
            var previous: String?
            for body in admit {
                let check: String
                switch (body.checkDevice, body.checkKey, body.canAdmit) {
                case let (device?, key?, true):
                    guard setup.checkDevices.contains(device),
                          !key.isEmpty, key.count <= 600, key.allSatisfy({ $0.isHexDigit })
                    else { throw OwnerApprovalFailure.unavailable }
                    check = "\(device):\(key)"
                case (nil, nil, false):
                    check = "none"
                default:
                    throw OwnerApprovalFailure.unavailable
                }
                guard body.deviceId.hasPrefix("dev_"), body.deviceId.count <= 64,
                      body.publicKey.count == 64, body.publicKey.allSatisfy({ $0.isHexDigit }),
                      body.deviceId.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "_" }),
                      previous.map({ $0 < body.deviceId }) ?? true
                else { throw OwnerApprovalFailure.unavailable }
                previous = body.deviceId
                lines += "id:\(body.deviceId)\nkey:\(body.publicKey)\ncheck:\(check)\nadmit:\(body.canAdmit ? 1 : 0)\nat:\(body.at)\n"
            }
            func lowerHex(_ text: String, _ count: Int) -> Bool {
                text.count == count && text.allSatisfy { $0.isHexDigit && !$0.isUppercase }
            }
            for grant in grants {
                guard !grant.canAdmit,
                      grant.admitterDeviceId.hasPrefix("dev_"), grant.admitterDeviceId.count <= 64,
                      grant.admitterDeviceId.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "_" }),
                      lowerHex(grant.pairingId, 32), lowerHex(grant.secretHash, 64),
                      grant.expiresAt >= grant.issuedAt, grant.expiresAt - grant.issuedAt == 600_000,
                      (grant.memberClass == "member" && grant.leaseExpiresAt == 0) ||
                      (grant.memberClass == "guest" && grant.leaseExpiresAt > grant.issuedAt && grant.leaseExpiresAt - grant.issuedAt <= 604_800_000),
                      grant.relay.utf8.count <= 256, grant.relay.utf8.allSatisfy({ $0 > 0x20 && $0 < 0x7f })
                else { throw OwnerApprovalFailure.unavailable }
                lines += "\(setup.domains.grant)\nadmitter:\(grant.admitterDeviceId)\npairing:\(grant.pairingId)\nsecret:\(grant.secretHash)\nadmit:0\nissued:\(grant.issuedAt)\nexpires:\(grant.expiresAt)\nclass:\(grant.memberClass)\nlease:\(grant.leaseExpiresAt)\n"
                if !grant.relay.isEmpty { lines += "relay:\(grant.relay)\n" }
            }
            let text = "\(setup.domains.endorse)\ncount:\(admit.count + grants.count)\n" + lines
            action = ApprovalDigest.hex(SHA256.hash(data: Data(text.utf8)))
        } else {
            action = ApprovalDigest.hex(SHA256.hash(data: Data("\(setup.domains.device)\nop:\(op)".utf8)))
        }
        return try sign(key, kind: "device", request: challenge, action: action, client: client,
                        deviceId: setup.checkDeviceId)
    }

    public static func signSettings(_ change: OwnerSettingsChange) async throws -> [String: Any] {
        guard SecureEnclave.isAvailable else { throw OwnerApprovalFailure.unavailable }
        let key = try await enrolledOwnerCheckKey(reason: change.reason, pin: nil)
        return try sign(key, kind: "settings", request: change.challenge, action: change.action,
                        client: change.client, deviceId: setup.checkDeviceId)
    }

    public static func signApproval(id: String, digest: String, client: String, reason: String) async throws -> [String: Any] {
        guard SecureEnclave.isAvailable else { throw OwnerApprovalFailure.unavailable }
        let key = try await enrolledOwnerCheckKey(reason: reason, pin: nil)
        return try sign(key, kind: "approve", request: id, action: digest, client: client,
                        deviceId: setup.checkDeviceId)
    }

    public static func signBrowser(sign: [String: Any], reason: String) async throws -> [String: Any] {
        func lowerHex(_ text: String?, _ range: ClosedRange<Int>) -> String? {
            guard let text, range.contains(text.count), text.allSatisfy({ $0.isHexDigit && !$0.isUppercase }) else { return nil }
            return text
        }
        guard SecureEnclave.isAvailable,
              sign["kind"] as? String == "browser",
              let request = sign["request"] as? String, !request.isEmpty, request.count <= 64,
              request.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "_" || $0 == "-" }),
              let action = lowerHex(sign["action"] as? String, 64...64),
              let nonce = lowerHex(sign["nonce"] as? String, 16...64),
              sign["client"] as? String == "",
              sign["device"] as? String == setup.checkDeviceId
        else { throw OwnerApprovalFailure.unavailable }
        let status = try await setup.call("remote.owner.key.status", Data("{}".utf8))
        let known = ((try? JSONSerialization.jsonObject(with: status)) as? [String: Any])?["keys"] as? [[String: Any]]
        let context = LAContext()
        context.localizedReason = reason
        let key = try loadOrCreateOwnerCheck(context: context)
        let id = OwnerKey.keyId(of: key.publicKey)
        guard (known ?? []).contains(where: {
            $0["keyId"] as? String == id && $0["device"] as? String == setup.checkDeviceId
        }) else { throw OwnerApprovalFailure.unavailable }
        return try Self.sign(key, kind: "browser", request: request, action: action, client: "",
                        deviceId: setup.checkDeviceId, nonce: nonce)
    }

    public static func signUnlock(request: ChatUnlockRequest, reason: String, enrollPin: String?) async throws -> [String: Any] {
        let context = LAContext()
        context.localizedReason = reason
        context.touchIDAuthenticationAllowableReuseDuration = 10
        let status = try await setup.call("remote.owner.key.status", Data("{}".utf8))
        let statusObject = (try? JSONSerialization.jsonObject(with: status)) as? [String: Any]
        if (statusObject?["ownerCheck"] as? [String: Any])?["enrolled"] as? Bool == true {
            let ownerKey = try loadOrCreateOwnerCheck(context: context)
            let ownerId = OwnerKey.keyId(of: ownerKey.publicKey)
            let enrolled = (statusObject?["keys"] as? [[String: Any]]) ?? []
            guard enrolled.contains(where: {
                $0["keyId"] as? String == ownerId && $0["device"] as? String == setup.checkDeviceId
            }) else { throw OwnerApprovalFailure.unavailable }
            return try sign(ownerKey, kind: "unlock", request: request.id, action: request.digest,
                            client: request.client, deviceId: setup.checkDeviceId)
        }
        let key = try loadOrCreate(context: context)
        let publicKey = key.publicKey
        let id = OwnerKey.keyId(of: publicKey)
        let known = statusObject?["keys"] as? [[String: Any]]
        if !(known ?? []).contains(where: { $0["keyId"] as? String == id }) {
            guard let enrollPin, !enrollPin.isEmpty else { throw OwnerApprovalFailure.needsPin }
            let action = ApprovalDigest.hex(SHA256.hash(data: publicKey))
            let proof = try sign(key, kind: "enroll", request: "enroll", action: action, client: "",
                                 deviceId: setup.deviceId)
            let params: [String: Any] = ["publicKey": OwnerKey.hex(publicKey), "device": setup.deviceId, "proof": proof, "pin": enrollPin]
            _ = try await setup.call(
                "remote.owner.key.register", try JSONSerialization.data(withJSONObject: params))
        }
        return try sign(key, kind: "unlock", request: request.id, action: request.digest, client: request.client,
                        deviceId: setup.deviceId)
    }
}
#endif
