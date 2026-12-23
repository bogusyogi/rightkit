import CryptoKit
import Foundation
import RightKitApprovals

// The approval, chat confirmation and admin queue calls to a paired computer. Each call names the method the
// computer expects, sends its fields and reads the answer. The sentence for an attachment that does not match
// comes from MeshChatWording.

private struct AdminList: Decodable {
    struct Row: Decodable {
        let id: String
        let machine: String
        let command: String
        let cwd: String?
        let reason: String
        let agent: String
        let commandHash: String
        let expiresMs: UInt64
        let triesLeft: Int
        let lastError: String?
    }
    let needsPassword: Bool
    let requests: [Row]
    let confirms: [ChatConfirmRow]?
}

private struct ApprovalsPendingReply: Decodable {
    let computerDevice: String?
    let approvals: [StructuredApprovalRow]
}

private struct ApprovalChallengeReply: Decodable {
    let nonce: String
    let expiresMs: UInt64
    let computerDevice: String?
    let phoneDevice: String?
}

private struct ApprovalReply: Decodable { let state: String? }

private struct ApprovalAttachmentPiece: Decodable {
    let offset: Int
    let data: String
}

private struct ConfirmAnswer: Decodable { let state: String? }

extension MeshChatClient {
    public func adminQueue(peer: Peer) async throws -> AdminQueue {
        let list: AdminList = try await call(peer, "admin.pending", params: [:], timeout: 20)
        let approvals = try await approvalsPending(peer: peer)
        return AdminQueue(
            needsPassword: list.needsPassword,
            requests: list.requests.map { row in
                AdminRequest(
                    id: row.id, machine: row.machine, command: row.command, folder: row.cwd, reason: row.reason,
                    agent: row.agent, commandHash: row.commandHash,
                    expires: Date(timeIntervalSince1970: Double(row.expiresMs) / 1000),
                    triesLeft: row.triesLeft, lastError: row.lastError
                )
            },
            confirms: (list.confirms ?? []).map { row in
                ChatConfirmRequest(
                    id: row.id, messageID: row.messageId, senderName: row.senderName,
                    senderDeviceID: row.senderDeviceId, senderRole: row.senderRole, chat: row.chat,
                    summary: row.summary, requestedMs: row.requestedMs,
                    expires: Date(timeIntervalSince1970: Double(row.expiresMs) / 1000), payloadHash: row.payloadHash
                )
            },
            approvals: approvals
        )
    }

    public func approvalsPending(peer: Peer) async throws -> [StructuredApproval] {
        let reply: ApprovalsPendingReply = try await call(peer, "approvals.pending", params: [:], timeout: 20)
        let computer = reply.computerDevice ?? peer.id
        return reply.approvals.map { row in
            StructuredApproval(
                id: row.id, requestID: row.requestId, requester: row.requester, computerDevice: computer,
                operation: row.operation, operationHash: row.operationHash, requestedMs: row.requestedMs,
                expires: Date(timeIntervalSince1970: Double(row.expiresMs) / 1000), payloadHash: row.payloadHash
            )
        }
    }

    public func approvalAttachment(peer: Peer, approval: StructuredApproval) async throws -> Data {
        let wrong = ChatError(
            code: "attachment_mismatch", message: configuration.wording.attachmentMismatch, retryable: false
        )
        guard let named = approval.fields?.attachment, named.size > 0, named.size <= 4 * 1024 * 1024 else { throw wrong }
        var file = Data()
        while file.count < named.size {
            let piece: ApprovalAttachmentPiece = try await call(
                peer, "approvals.attachment",
                params: ["id": approval.id, "ref": named.ref, "offset": file.count], timeout: 20
            )
            guard piece.offset == file.count, let bytes = Data(base64Encoded: piece.data),
                  !bytes.isEmpty, file.count + bytes.count <= named.size else { throw wrong }
            file.append(bytes)
        }
        guard SHA256.hash(data: file).map({ String(format: "%02x", $0) }).joined() == named.sha256 else { throw wrong }
        return file
    }

    public func approvalChallenge(peer: Peer, approval: StructuredApproval) async throws -> AdminChallenge {
        let got: ApprovalChallengeReply = try await call(peer, "approvals.challenge", params: ["id": approval.id], timeout: 20)
        return AdminChallenge(
            nonce: got.nonce, expiresMs: got.expiresMs,
            computerDevice: got.computerDevice ?? peer.id, phoneDevice: got.phoneDevice ?? ""
        )
    }

    public func approvalApprove(peer: Peer, approval: StructuredApproval, signature: AdminSignature, grant: ApprovalGrant) async throws {
        let params: [String: Any] = [
            "id": approval.id, "payloadHash": approval.payloadHash,
            "sig": signature.sig, "nonce": signature.nonce, "keyId": signature.keyID,
            "grant": grant.wire,
        ]
        let _: ApprovalReply = try await call(peer, "approvals.approve", params: params, timeout: 30)
    }

    public func approvalDecline(peer: Peer, approval: StructuredApproval) async throws {
        let _: ApprovalReply = try await call(peer, "approvals.deny", params: ["id": approval.id], timeout: 20)
    }

    public func chatConfirmChallenge(peer: Peer, request: ChatConfirmRequest) async throws -> AdminChallenge {
        let got: ApprovalChallengeReply = try await call(peer, "confirm.challenge", params: ["id": request.id], timeout: 20)
        return AdminChallenge(
            nonce: got.nonce, expiresMs: got.expiresMs,
            computerDevice: got.computerDevice ?? peer.id, phoneDevice: got.phoneDevice ?? ""
        )
    }

    public func chatConfirmApprove(peer: Peer, request: ChatConfirmRequest, signature: AdminSignature) async throws {
        let params: [String: Any] = [
            "id": request.id, "payloadHash": request.payloadHash,
            "sig": signature.sig, "nonce": signature.nonce, "keyId": signature.keyID,
        ]
        let _: ConfirmAnswer = try await call(peer, "confirm.approve", params: params, timeout: 30)
    }

    public func chatConfirmStatus(peer: Peer, request: ChatConfirmRequest) async throws -> String {
        let answer: ConfirmAnswer = try await call(peer, "confirm.status", params: ["id": request.id], timeout: 20)
        return answer.state ?? "unknown"
    }

    public func chatConfirmDecline(peer: Peer, request: ChatConfirmRequest) async throws {
        let _: ConfirmAnswer = try await call(peer, "confirm.deny", params: ["id": request.id], timeout: 20)
    }
}
