import CryptoKit
import Foundation
import RightKitMeshClient

public struct InboxActChallenge: Sendable, Equatable {
    public let requestID: String
    public let retry: Int
    public let digest: String
    public let nonce: String
    public let expiresMs: UInt64
    public let computerDevice: String
    public let phoneDevice: String

    public init(
        requestID: String, retry: Int, digest: String, nonce: String, expiresMs: UInt64, computerDevice: String,
        phoneDevice: String
    ) {
        self.requestID = requestID
        self.retry = retry
        self.digest = digest
        self.nonce = nonce
        self.expiresMs = expiresMs
        self.computerDevice = computerDevice
        self.phoneDevice = phoneDevice
    }
}

extension OwnerSigningDomains {
    public func inboxActDigest(item: AgentInboxItem, action: AgentInboxItem.Action, retry: Int) -> String {
        let text = "\(inboxDigestDomain)\nitem:\(item.id)\naction:\(action.id)\nretry:\(retry)\n"
            + "finding:\(item.finding)\nlabel:\(action.label)\nevidence:\(item.evidenceCount)"
        return SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    public func inboxActMessage(computer: String, phone: String, requestID: String, digest: String,
                                nonce: String, expiresMs: UInt64) -> Data {
        var out = Data()
        for part in [inboxTag, computer, phone, requestID, digest, nonce, String(expiresMs)] {
            let bytes = Data(part.utf8)
            var length = UInt64(bytes.count).littleEndian
            withUnsafeBytes(of: &length) { out.append(contentsOf: $0) }
            out.append(bytes)
        }
        return out
    }
}


private struct ActChallengeReply: Decodable {
    let requestId: String
    let retry: Int
    let digest: String
    let nonce: String
    let expiresMs: UInt64
    let computerDevice: String?
    let phoneDevice: String?
}

private struct ActStarted: Decodable {
    let taskID: String?

    private enum CodingKeys: String, CodingKey { case taskID = "task_id" }
}

extension MeshChatClient {
    public func inboxActChallenge(peer: Peer, item: AgentInboxItem, action: AgentInboxItem.Action) async throws -> InboxActChallenge {
        let params: [String: Any] = ["id": item.id, "action": action.id]
        let got: ActChallengeReply = try await call(peer, "inbox.act.challenge", params: params, timeout: 30)
        return InboxActChallenge(
            requestID: got.requestId, retry: got.retry, digest: got.digest, nonce: got.nonce, expiresMs: got.expiresMs,
            computerDevice: got.computerDevice ?? peer.id, phoneDevice: got.phoneDevice ?? "")
    }

    public func inboxAct(peer: Peer, item: AgentInboxItem, action: AgentInboxItem.Action, retry: Int,
                  signature: AdminSignature) async throws -> String {
        let params: [String: Any] = [
            "id": item.id, "action": action.id, "retry": retry,
            "sig": signature.sig, "nonce": signature.nonce, "keyId": signature.keyID,
        ]
        let started: ActStarted = try await call(peer, "inbox.act", params: params, timeout: 60)
        return started.taskID ?? ""
    }
}
