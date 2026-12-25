import Foundation
import Observation
import RightKitApprovals

/// The approval calls to a paired computer.
public protocol ApprovalMeshClient: Sendable {
    func chatConfirmChallenge(peer: Peer, request: ChatConfirmRequest) async throws -> AdminChallenge
    func chatConfirmApprove(peer: Peer, request: ChatConfirmRequest, signature: AdminSignature) async throws
    func chatConfirmStatus(peer: Peer, request: ChatConfirmRequest) async throws -> String
    func chatConfirmDecline(peer: Peer, request: ChatConfirmRequest) async throws
    func approvalAttachment(peer: Peer, approval: StructuredApproval) async throws -> Data
    func approvalChallenge(peer: Peer, approval: StructuredApproval) async throws -> AdminChallenge
    func approvalApprove(peer: Peer, approval: StructuredApproval, signature: AdminSignature, grant: ApprovalGrant) async throws
    func approvalDecline(peer: Peer, approval: StructuredApproval) async throws
    func adminChallenge(peer: Peer, request: AdminRequest) async throws -> AdminChallenge
    func adminApprove(peer: Peer, request: AdminRequest, password: Data?, signature: AdminSignature?) async throws
    func adminDecline(peer: Peer, request: AdminRequest) async throws
    func adminProgress(peer: Peer, id: String) async throws -> AdminProgress
    func adminOfferKey(peer: Peer, publicKey: Data) async throws
}

extension MeshChatClient: ApprovalMeshClient {}

/// The domain labels the computers verify. The host names its own.
public struct ApprovalDomains: Sendable {
    public let operation: String
    public let payload: String
    public let confirmApprove: String
    public let adminApprove: String

    public init(operation: String, payload: String, confirmApprove: String, adminApprove: String) {
        self.operation = operation
        self.payload = payload
        self.confirmApprove = confirmApprove
        self.adminApprove = adminApprove
    }
}

/// Where a one-tap approval stands.
public enum ApprovalStage: Equatable, Sendable {
    case review
    case sending
    case done(String, ok: Bool)

    /// The sheet cannot be swiped away while the answer is on its way.
    public var blocksDismissal: Bool { self == .sending }
}

public struct ChatConfirmWording: Sendable {
    public let reason: @Sendable (_ request: ChatConfirmRequest, _ summary: String) -> String
    public let notEnrolled: String
    public let digestMismatch: String
    public let noApprovingDevice: String
    public let approvedRecorded: String
    public let outcome: @Sendable (_ state: String) -> String
    public let approved: String
    public let declineUnconfirmed: String

    public init(
        reason: @escaping @Sendable (_ request: ChatConfirmRequest, _ summary: String) -> String,
        notEnrolled: String, digestMismatch: String, noApprovingDevice: String, approvedRecorded: String,
        outcome: @escaping @Sendable (_ state: String) -> String, approved: String, declineUnconfirmed: String
    ) {
        self.reason = reason
        self.notEnrolled = notEnrolled
        self.digestMismatch = digestMismatch
        self.noApprovingDevice = noApprovingDevice
        self.approvedRecorded = approvedRecorded
        self.outcome = outcome
        self.approved = approved
        self.declineUnconfirmed = declineUnconfirmed
    }
}

/// Confirming or declining one request that came to a chat.
@MainActor @Observable
public final class ChatConfirmFlow {
    public private(set) var stage: ApprovalStage = .review
    public private(set) var notice: String?

    private let client: any ApprovalMeshClient
    private let computer: Peer
    private let request: ChatConfirmRequest
    private let key: any ApprovalSigning
    private let domains: ApprovalDomains
    private let wording: ChatConfirmWording

    public init(
        client: any ApprovalMeshClient, computer: Peer, request: ChatConfirmRequest, key: any ApprovalSigning,
        domains: ApprovalDomains, wording: ChatConfirmWording
    ) {
        self.client = client
        self.computer = computer
        self.request = request
        self.key = key
        self.domains = domains
        self.wording = wording
    }

    private var reason: String {
        let summary = request.summary.count > 120 ? String(request.summary.prefix(120)) + "..." : request.summary
        return wording.reason(request, summary)
    }

    public func approve(refreshed: @MainActor () async -> Void) async {
        notice = nil
        guard key.isEnrolled else {
            notice = wording.notEnrolled
            return
        }
        guard ApprovalDigest.confirmPayloadHash(request, domain: domains.payload) == request.payloadHash else {
            notice = wording.digestMismatch
            return
        }
        stage = .sending
        do {
            let challenge = try await client.chatConfirmChallenge(peer: computer, request: request)
            guard !challenge.phoneDevice.isEmpty else {
                fail(wording.noApprovingDevice)
                return
            }
            let message = ApprovalDigest.approveMessage(
                domain: domains.confirmApprove, computer: challenge.computerDevice, phone: challenge.phoneDevice,
                requestID: request.id, digest: request.payloadHash, nonce: challenge.nonce,
                expiresMs: challenge.expiresMs
            )
            let der = try await key.sign(message, reason: reason)
            let publicKey = try key.publicKeyData()
            let signature = AdminSignature(
                sig: der.map { String(format: "%02x", $0) }.joined(),
                nonce: challenge.nonce, keyID: key.keyID(of: publicKey)
            )
            try await client.chatConfirmApprove(peer: computer, request: request, signature: signature)
        } catch {
            if let words = key.failureMessage(for: error) {
                fail(words)
                return
            }
            let state = (try? await client.chatConfirmStatus(peer: computer, request: request)) ?? "unknown"
            if state == "approved" {
                stage = .done(wording.approvedRecorded, ok: true)
                await refreshed()
            } else {
                fail(wording.outcome(state))
            }
            return
        }
        stage = .done(wording.approved, ok: true)
        await refreshed()
    }

    /// True once the computer has taken the answer, so the host can close.
    public func decline(refreshed: @MainActor () async -> Void) async -> Bool {
        stage = .sending
        do {
            try await client.chatConfirmDecline(peer: computer, request: request)
            await refreshed()
            return true
        } catch {
            await refreshed()
            fail(wording.declineUnconfirmed)
            return false
        }
    }

    private func fail(_ message: String) {
        notice = message
        stage = .review
    }
}

public struct StructuredApprovalWording: Sendable {
    public let reason: @Sendable (_ approval: StructuredApproval) -> String
    public let classRefusal: @Sendable (_ approvalClass: ApprovalClass) -> String?
    public let notEnrolled: String
    public let digestMismatch: String
    public let noApprovingDevice: String
    public let notAPicture: String
    public let unconfirmed: String
    public let approved: @Sendable (_ approval: StructuredApproval, _ grant: ApprovalGrant) -> String
    public let declineUnconfirmed: String

    public init(
        reason: @escaping @Sendable (_ approval: StructuredApproval) -> String,
        classRefusal: @escaping @Sendable (_ approvalClass: ApprovalClass) -> String?,
        notEnrolled: String, digestMismatch: String, noApprovingDevice: String, notAPicture: String,
        unconfirmed: String,
        approved: @escaping @Sendable (_ approval: StructuredApproval, _ grant: ApprovalGrant) -> String,
        declineUnconfirmed: String
    ) {
        self.reason = reason
        self.classRefusal = classRefusal
        self.notEnrolled = notEnrolled
        self.digestMismatch = digestMismatch
        self.noApprovingDevice = noApprovingDevice
        self.notAPicture = notAPicture
        self.unconfirmed = unconfirmed
        self.approved = approved
        self.declineUnconfirmed = declineUnconfirmed
    }
}

/// Answering one structured operation, with the file attached to it. `Picture` is the host's decoded image type.
@MainActor @Observable
public final class StructuredApprovalFlow<Picture> {
    public enum AttachedFile {
        case loading
        case shown(Picture)
        case notHeld
        case blocked(String)
    }

    public private(set) var stage: ApprovalStage = .review
    public private(set) var notice: String?
    public private(set) var file: AttachedFile = .loading

    private let client: any ApprovalMeshClient
    private let computer: Peer
    private let approval: StructuredApproval
    private let key: any ApprovalSigning
    private let domains: ApprovalDomains
    private let wording: StructuredApprovalWording
    private let decode: (Data) -> Picture?

    public init(
        client: any ApprovalMeshClient, computer: Peer, approval: StructuredApproval, key: any ApprovalSigning,
        domains: ApprovalDomains, wording: StructuredApprovalWording, decode: @escaping (Data) -> Picture?
    ) {
        self.client = client
        self.computer = computer
        self.approval = approval
        self.key = key
        self.domains = domains
        self.wording = wording
        self.decode = decode
    }

    public var fileSettled: Bool {
        if approval.fields?.attachment == nil { return true }
        switch file {
        case .shown, .notHeld: return true
        case .loading, .blocked: return false
        }
    }

    public func fetchFile() async {
        guard let named = approval.fields?.attachment else { return }
        guard named.mime == "image/jpeg" else {
            file = .notHeld
            return
        }
        file = .loading
        do {
            let data = try await client.approvalAttachment(peer: computer, approval: approval)
            file = decode(data).map(AttachedFile.shown) ?? .blocked(wording.notAPicture)
        } catch let error as ChatError where ["not_found", "unknown_method"].contains(error.code) {
            file = .notHeld
        } catch {
            file = .blocked(error.localizedDescription)
        }
    }

    private var approvalClass: ApprovalClass { ApprovalClass.of(approval.fields) }

    private var hashesMatch: Bool {
        ApprovalDigest.operationHash(approval.operation, domain: domains.operation) == approval.operationHash
            && ApprovalDigest.approvalPayloadHash(approval, domain: domains.payload) == approval.payloadHash
    }

    public func approve(_ grant: ApprovalGrant, refreshed: @MainActor () async -> Void) async {
        notice = nil
        guard approvalClass.grants.contains(grant) else {
            notice = wording.classRefusal(approvalClass)
            return
        }
        guard key.isEnrolled else {
            notice = wording.notEnrolled
            return
        }
        guard hashesMatch else {
            notice = wording.digestMismatch
            return
        }
        stage = .sending
        do {
            let challenge = try await client.approvalChallenge(peer: computer, approval: approval)
            guard !challenge.phoneDevice.isEmpty else {
                fail(wording.noApprovingDevice)
                return
            }
            let message = ApprovalDigest.approveMessage(
                domain: domains.confirmApprove, computer: challenge.computerDevice, phone: challenge.phoneDevice,
                requestID: approval.id, digest: approval.payloadHash, nonce: challenge.nonce,
                expiresMs: challenge.expiresMs
            )
            let der = try await key.sign(message, reason: wording.reason(approval))
            let publicKey = try key.publicKeyData()
            let signature = AdminSignature(
                sig: der.map { String(format: "%02x", $0) }.joined(),
                nonce: challenge.nonce, keyID: key.keyID(of: publicKey)
            )
            try await client.approvalApprove(peer: computer, approval: approval, signature: signature, grant: grant)
        } catch {
            if let words = key.failureMessage(for: error) {
                fail(words)
                return
            }
            await refreshed()
            fail(wording.unconfirmed)
            return
        }
        stage = .done(wording.approved(approval, grant), ok: true)
        await refreshed()
    }

    /// True once the computer has taken the answer, so the host can close.
    public func decline(refreshed: @MainActor () async -> Void) async -> Bool {
        stage = .sending
        do {
            try await client.approvalDecline(peer: computer, approval: approval)
            await refreshed()
            return true
        } catch {
            await refreshed()
            fail(wording.declineUnconfirmed)
            return false
        }
    }

    private func fail(_ message: String) {
        notice = message
        stage = .review
    }
}
