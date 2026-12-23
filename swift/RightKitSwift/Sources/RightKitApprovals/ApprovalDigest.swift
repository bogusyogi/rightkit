import CryptoKit
import Foundation

/// The digests and signed messages of the approval flows. Every domain label is a wire constant
/// the verifying computer expects, so the app passes in the label it signs under.
public enum ApprovalDigest {
    /// Each part, as its UTF-8 bytes, prefixed with its byte count as a little-endian UInt64.
    public static func framed(_ parts: [String]) -> Data {
        var out = Data()
        for part in parts {
            let bytes = Data(part.utf8)
            var length = UInt64(bytes.count).littleEndian
            withUnsafeBytes(of: &length) { out.append(contentsOf: $0) }
            out.append(bytes)
        }
        return out
    }

    static func hex(_ digest: SHA256.Digest) -> String {
        digest.map { String(format: "%02x", $0) }.joined()
    }

    public static func operationHash(_ canonical: String, domain: String) -> String {
        hex(SHA256.hash(data: framed([domain, canonical])))
    }

    public static func confirmPayloadHash(_ request: ChatConfirmRequest, domain: String) -> String {
        let parts = [
            domain, request.id, request.messageID, request.senderDeviceID, request.senderName,
            request.senderRole, request.chat, request.summary, String(request.requestedMs),
        ]
        return hex(SHA256.hash(data: framed(parts)))
    }

    public static func approvalPayloadHash(_ approval: StructuredApproval, domain: String) -> String {
        hex(SHA256.hash(data: framed([
            domain, approval.id, approval.requestID, approval.computerDevice,
            approval.requester, "unclassified", "approvals", approval.operation, String(approval.requestedMs),
        ])))
    }

    /// The message the owner's key signs to approve: domain, computer, phone, request, the bound
    /// digest, nonce and expiry, in that order.
    public static func approveMessage(
        domain: String, computer: String, phone: String, requestID: String, digest: String,
        nonce: String, expiresMs: UInt64
    ) -> Data {
        framed([domain, computer, phone, requestID, digest, nonce, String(expiresMs)])
    }
}
