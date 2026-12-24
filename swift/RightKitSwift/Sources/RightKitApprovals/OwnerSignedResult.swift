#if os(macOS)
import Foundation
import RightKitEngineClient

/// The answer to a signing command: `{"status": "signed", "sig": <JSON text>}` or `{"status": "rejected",
/// "reason": invalid | cancelled | needs_pin | engine | unavailable}`, an engine refusal with its `code`
/// and `message`.
extension OwnerApprovalSigning {
    private static func rejected(_ reason: String) -> [String: String] { ["status": "rejected", "reason": reason] }

    /// `op` is `settings`, `approve`, `recover` or a device operation, which alone shows `reason`.
    @MainActor
    public static func signedResult(
        _ command: [String: Any], reason: String, approveReason: String,
        settings: ([String: Any]) -> OwnerSettingsChange?, engineRefused: (EngineError) -> Void
    ) async -> [String: String] {
        do {
            guard let sig = try await signature(
                command, reason: reason, approveReason: approveReason, settings: settings)
            else { return rejected("invalid") }
            let data = try JSONSerialization.data(withJSONObject: sig)
            return ["status": "signed", "sig": String(decoding: data, as: UTF8.self)]
        } catch OwnerApprovalFailure.cancelled {
            return rejected("cancelled")
        } catch OwnerApprovalFailure.needsPin {
            return rejected("needs_pin")
        } catch let error as EngineError {
            engineRefused(error)
            return ["status": "rejected", "reason": "engine", "code": error.code, "message": error.message]
        } catch {
            return rejected("unavailable")
        }
    }

    /// Binds the enrolled owner key to this device: `{"status": "bound"}` or a rejection.
    @MainActor
    public static func bindResult(_ command: [String: Any], reason: String) async -> [String: String] {
        guard command["op"] is String, command["challenge"] is String, command["client"] is String
        else { return rejected("invalid") }
        do {
            try await bindEnrolled(reason: reason)
            return ["status": "bound"]
        } catch OwnerApprovalFailure.cancelled {
            return rejected("cancelled")
        } catch {
            return rejected("unavailable")
        }
    }

    /// nil when the command is incomplete.
    @MainActor
    private static func signature(
        _ command: [String: Any], reason: String, approveReason: String,
        settings: ([String: Any]) -> OwnerSettingsChange?
    ) async throws -> [String: Any]? {
        guard let op = command["op"] as? String, let challenge = command["challenge"] as? String,
              let client = command["client"] as? String else { return nil }
        switch op {
        case "settings":
            guard let change = settings(command) else { return nil }
            return try await signSettings(change)
        case "approve":
            guard let digest = command["digest"] as? String, !digest.isEmpty else { return nil }
            return try await signApproval(id: challenge, digest: digest, client: client, reason: approveReason)
        case "recover":
            guard let pin = command["pin"] as? String, !pin.isEmpty else { return nil }
            return try await signRecover(challenge: challenge, client: client, repair: false, newPin: pin)
        default:
            let fields = command["admit"] as? [String: Any]
            var admit: [OwnerEndorseBody]?
            if let fields {
                guard let items = fields["endorse"] as? [[String: Any]] else { return nil }
                let bodies = items.compactMap(OwnerEndorseBody.init(wire:))
                guard bodies.count == items.count else { return nil }
                admit = bodies
            }
            let items = fields?["grants"] as? [[String: Any]] ?? []
            let grants = items.compactMap(OwnerTokenGrant.init(wire:))
            guard grants.count == items.count else { return nil }
            return try await signDevice(
                op: op, challenge: challenge, client: client, reason: reason,
                admit: admit, grants: grants, pin: command["pin"] as? String)
        }
    }
}

extension OwnerEndorseBody {
    init?(wire item: [String: Any]) {
        guard let deviceId = item["deviceId"] as? String,
              let publicKey = item["publicKey"] as? String,
              let canAdmit = item["canAdmit"] as? Bool,
              let at = (item["at"] as? NSNumber)?.uint64Value else { return nil }
        self.init(
            deviceId: deviceId, publicKey: publicKey, checkDevice: item["checkDevice"] as? String,
            checkKey: item["checkKey"] as? String, canAdmit: canAdmit, at: at)
    }
}

extension OwnerTokenGrant {
    init?(wire item: [String: Any]) {
        guard let admitter = item["admitterDeviceId"] as? String,
              let pairingId = item["pairingId"] as? String,
              let secretHash = item["secretHash"] as? String,
              let canAdmit = item["canAdmit"] as? Bool,
              let issuedAt = (item["issuedAt"] as? NSNumber)?.uint64Value,
              let expiresAt = (item["expiresAt"] as? NSNumber)?.uint64Value,
              let memberClass = item["memberClass"] as? String,
              let leaseExpiresAt = (item["leaseExpiresAt"] as? NSNumber)?.uint64Value else { return nil }
        self.init(
            admitterDeviceId: admitter, pairingId: pairingId, secretHash: secretHash,
            canAdmit: canAdmit, issuedAt: issuedAt, expiresAt: expiresAt,
            memberClass: memberClass, leaseExpiresAt: leaseExpiresAt, relay: item["relay"] as? String ?? "")
    }
}
#endif
