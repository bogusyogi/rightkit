#if canImport(CryptoKit) && canImport(LocalAuthentication) && !os(watchOS)
import Foundation
import Security

public struct ApprovalProof: Encodable, Equatable, Sendable {
    public let keyId: String
    public let publicKey: String
    public let nonce: String
    public let issuedMs: UInt64
    public let expiresMs: UInt64
    public let signature: String
}

public struct ExecpolicyAmendmentBody: Encodable, Sendable {
    enum Outer: String, CodingKey { case approved = "approved_execpolicy_amendment" }
    enum Inner: String, CodingKey { case proposed = "proposed_execpolicy_amendment" }
    public let proposed: [String]

    public init(proposed: [String]) {
        self.proposed = proposed
    }

    public func encode(to encoder: Encoder) throws {
        var outer = encoder.container(keyedBy: Outer.self)
        var inner = outer.nestedContainer(keyedBy: Inner.self, forKey: .approved)
        try inner.encode(proposed, forKey: .proposed)
    }
}

public struct ApprovalDecisionBody: Encodable, Sendable {
    public let toolCallId: String?
    public let planId: String?
    public let approved: Bool
    public let approvalId: String
    public let sessionId: String
    public let workspaceId: String
    public let kind: String
    public let effectDigest: String
    public let destination: String
    public let revision: UInt64
    public let expiresMs: UInt64
    public let displayDigest: String
    public let proof: ApprovalProof?
    public let decision: ExecpolicyAmendmentBody?

    public init(
        toolCallId: String?, planId: String?, approved: Bool, binding: ApprovalBinding,
        proof: ApprovalProof?, decision: ExecpolicyAmendmentBody?
    ) {
        self.toolCallId = toolCallId
        self.planId = planId
        self.approved = approved
        approvalId = binding.approvalId
        sessionId = binding.sessionId
        workspaceId = binding.workspaceId
        kind = binding.kind
        effectDigest = binding.effectDigest
        destination = binding.destination
        revision = binding.revision
        expiresMs = binding.expiresMs
        displayDigest = binding.displayDigest
        self.proof = proof
        self.decision = decision
    }
}

public struct ApprovalProofBuilder: Sendable {
    static let scope = "approve"

    public let domain: String
    public let deviceKey: ApprovalDeviceKey

    /// - Parameters:
    ///   - domain: the first signed field; the verifying computer expects the same string.
    ///   - deviceKey: the key that signs.
    public init(domain: String, deviceKey: ApprovalDeviceKey) {
        self.domain = domain
        self.deviceKey = deviceKey
    }

    public func signingMessage(binding: ApprovalBinding, computerDevice: String, nonce: String, issuedMs: UInt64) -> Data {
        var out = Data()
        let parts = [
            domain, computerDevice, binding.approvalId, binding.sessionId, binding.workspaceId,
            binding.kind, Self.scope, binding.effectDigest, binding.displayDigest, binding.destination,
            String(binding.revision), nonce, String(issuedMs), String(binding.expiresMs),
        ]
        for part in parts {
            let bytes = Data(part.utf8)
            var length = UInt64(bytes.count).littleEndian
            withUnsafeBytes(of: &length) { out.append(contentsOf: $0) }
            out.append(bytes)
        }
        return out
    }

    static func makeNonce() throws -> String {
        var bytes = [UInt8](repeating: 0, count: 16)
        guard SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) == errSecSuccess else {
            throw ApprovalDeviceKey.Failure.failed
        }
        return bytes.map { String(format: "%02x", $0) }.joined()
    }

    public func sign(
        binding: ApprovalBinding, display: ApprovalDisplay, computerDevice: String, nowMs: UInt64
    ) async throws -> ApprovalProof {
        guard binding.expiresMs > nowMs else { throw ApprovalRefusal.expired }
        let publicKey = try deviceKey.enrolIfNeeded()
        let nonce = try Self.makeNonce()
        let message = signingMessage(binding: binding, computerDevice: computerDevice, nonce: nonce, issuedMs: nowMs)
        let signature = try await deviceKey.sign(message, context: deviceKey.context(reason: display.promptReason))
        return ApprovalProof(
            keyId: deviceKey.keyID(of: publicKey),
            publicKey: publicKey.map { String(format: "%02x", $0) }.joined(),
            nonce: nonce,
            issuedMs: nowMs,
            expiresMs: binding.expiresMs,
            signature: signature.map { String(format: "%02x", $0) }.joined()
        )
    }
}
#endif
