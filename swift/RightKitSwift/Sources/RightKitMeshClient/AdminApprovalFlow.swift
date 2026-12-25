#if canImport(LocalAuthentication) && !os(watchOS)
import Foundation
import Observation
import LocalAuthentication
import RightKitApprovals

/// The approval key with the saved admin passwords. One context from `context(reason:)` both reads the
/// saved password and signs, so the owner is asked once.
public protocol AdminApprovalKey: ApprovalSigning {
    func context(reason: String) -> LAContext
    func sign(_ message: Data, context: LAContext) async throws -> Data
    func remembers(computer: String) -> Bool
    func setRemembers(_ on: Bool, computer: String)
    func hasSavedPassword(computer: String) -> Bool
    func savePassword(_ password: Data, computer: String) throws
    func savedPassword(computer: String, context: LAContext) async -> Data?
    func forgetPassword(computer: String)
}

extension ApprovalKeyStore: AdminApprovalKey {}

/// Setting up this phone's approval key and offering its public half to the paired computers.
@MainActor @Observable
public final class ApprovalKeyEnrolment {
    public private(set) var fingerprint: String?
    public private(set) var problem: String?

    private let key: ApprovalKeyStore
    private let client: any ApprovalMeshClient
    private let peers: @MainActor () -> [Peer]
    private let noneReached: String

    public init(
        key: ApprovalKeyStore, client: any ApprovalMeshClient, peers: @escaping @MainActor () -> [Peer],
        noneReached: String
    ) {
        self.key = key
        self.client = client
        self.peers = peers
        self.noneReached = noneReached
    }

    public func refresh() {
        fingerprint = key.isEnrolled ? (try? key.publicKeyData()).map { key.fingerprint(of: $0) } : nil
    }

    /// Replaces any key with a new one and offers it to every computer.
    public func enrol() {
        do {
            fingerprint = key.fingerprint(of: try key.enrol())
            problem = nil
            Task { await offer() }
        } catch {
            problem = key.failureMessage(for: error)
        }
    }

    public func offer() async {
        guard let publicKey = try? key.publicKeyData() else { return }
        var reached = false
        for peer in peers() {
            if (try? await client.adminOfferKey(peer: peer, publicKey: publicKey)) != nil { reached = true }
        }
        problem = reached || peers().isEmpty ? nil : noneReached
    }

    public func remove() {
        key.remove()
        refresh()
    }
}

public struct AdminApprovalWording: Sendable {
    public let reason: @Sendable (_ command: String, _ machine: String) -> String
    public let notConfirmed: String
    public let savedPasswordUnreadable: String
    public let noApprovingDevice: @Sendable (_ machine: String) -> String
    public let unreachable: @Sendable (_ machine: String) -> String
    public let wrongPassword: String
    public let ranTooLong: String
    public let finished: @Sendable (_ exitCode: Int) -> String
    public let noExitCode: String
    public let denied: String
    public let expired: String
    public let lostContact: @Sendable (_ machine: String) -> String

    public init(
        reason: @escaping @Sendable (_ command: String, _ machine: String) -> String,
        notConfirmed: String, savedPasswordUnreadable: String,
        noApprovingDevice: @escaping @Sendable (_ machine: String) -> String,
        unreachable: @escaping @Sendable (_ machine: String) -> String,
        wrongPassword: String, ranTooLong: String,
        finished: @escaping @Sendable (_ exitCode: Int) -> String,
        noExitCode: String, denied: String, expired: String,
        lostContact: @escaping @Sendable (_ machine: String) -> String
    ) {
        self.reason = reason
        self.notConfirmed = notConfirmed
        self.savedPasswordUnreadable = savedPasswordUnreadable
        self.noApprovingDevice = noApprovingDevice
        self.unreachable = unreachable
        self.wrongPassword = wrongPassword
        self.ranTooLong = ranTooLong
        self.finished = finished
        self.noExitCode = noExitCode
        self.denied = denied
        self.expired = expired
        self.lostContact = lostContact
    }
}

/// Approving or denying one administrator command, then watching it run.
@MainActor @Observable
public final class AdminApprovalFlow {
    public enum Stage: Equatable, Sendable {
        case review
        case password
        case sending
        case running
        case done(String, ok: Bool)

        /// The sheet cannot be swiped away while the answer is on its way or the command runs.
        public var blocksDismissal: Bool { self == .sending || self == .running }
    }

    public private(set) var stage: Stage = .review
    /// What the owner is typing. `sceneChanged(active:)` drops it.
    public var password = ""
    public var canSend: Bool { !password.isEmpty }
    public private(set) var notice: String?
    public private(set) var triesLeft: Int
    public var remember: Bool

    private let client: any ApprovalMeshClient
    private let computer: Peer
    private let request: AdminRequest
    private let key: any AdminApprovalKey
    private let domains: ApprovalDomains
    private let wording: AdminApprovalWording

    public init(
        client: any ApprovalMeshClient, computer: Peer, request: AdminRequest,
        key: any AdminApprovalKey, domains: ApprovalDomains, wording: AdminApprovalWording
    ) {
        self.client = client
        self.computer = computer
        self.request = request
        self.key = key
        self.domains = domains
        self.wording = wording
        triesLeft = request.triesLeft
        remember = key.remembers(computer: computer.id)
        notice = request.lastError == "wrong_password" ? wording.wrongPassword : nil
    }

    /// Drops a typed password when the app or the view goes away.
    public func sceneChanged(active: Bool) {
        if !active { password = "" }
    }

    /// A saved password is read only by the approval key's context, so without the key it is typed again.
    private func usesSavedPassword(_ needsPassword: Bool) -> Bool {
        needsPassword && key.isEnrolled && key.remembers(computer: computer.id)
            && key.hasSavedPassword(computer: computer.id)
    }

    private var reason: String {
        let command = request.command.count > 120 ? String(request.command.prefix(120)) + "..." : request.command
        return wording.reason(command, request.machine)
    }

    /// `confirmOwner` is the host's own owner check, used when this phone holds no approval key.
    /// `needsPassword` is what the computer asks for now; the host passes its latest value on each call.
    public func approve(
        needsPassword: Bool, confirmOwner: @MainActor (_ reason: String) async -> Bool, refreshed: @MainActor () async -> Void
    ) async {
        notice = nil
        if !key.isEnrolled {
            guard await confirmOwner(reason) else {
                notice = wording.notConfirmed
                return
            }
        }
        if needsPassword && !usesSavedPassword(needsPassword) {
            stage = .password
        } else {
            await send(needsPassword: needsPassword, refreshed: refreshed)
        }
    }

    public func send(needsPassword: Bool, refreshed: @MainActor () async -> Void) async {
        let saved = usesSavedPassword(needsPassword)
        guard stage == .password || !needsPassword || saved else { return }
        let typed = needsPassword && !saved ? password : ""
        if needsPassword && !saved && !canSend { return }
        password = ""
        var bytes: Data? = needsPassword && !saved ? Data(typed.utf8) : nil
        defer { bytes?.wipe() }
        stage = .sending
        notice = nil
        do {
            var signature: AdminSignature?
            if key.isEnrolled {
                nonisolated(unsafe) let context = key.context(reason: reason)
                if saved {
                    guard let found = await key.savedPassword(computer: computer.id, context: context) else {
                        fail(wording.savedPasswordUnreadable)
                        key.forgetPassword(computer: computer.id)
                        return
                    }
                    bytes = found
                }
                let challenge = try await client.adminChallenge(peer: computer, request: request)
                guard !challenge.phoneDevice.isEmpty else {
                    fail(wording.noApprovingDevice(request.machine))
                    return
                }
                let message = ApprovalDigest.approveMessage(
                    domain: domains.adminApprove, computer: challenge.computerDevice, phone: challenge.phoneDevice,
                    requestID: request.id, digest: request.commandHash, nonce: challenge.nonce,
                    expiresMs: challenge.expiresMs
                )
                let der = try await key.sign(message, context: context)
                let publicKey = try key.publicKeyData()
                signature = AdminSignature(
                    sig: der.map { String(format: "%02x", $0) }.joined(),
                    nonce: challenge.nonce, keyID: key.keyID(of: publicKey)
                )
                if needsPassword && !saved {
                    key.setRemembers(remember, computer: computer.id)
                    if remember, let bytes { try? key.savePassword(bytes, computer: computer.id) }
                }
            }
            try await client.adminApprove(peer: computer, request: request, password: bytes, signature: signature)
        } catch {
            if let words = key.failureMessage(for: error) {
                fail(words)
            } else if let error = error as? ChatError {
                fail(error.message)
            } else {
                fail(wording.unreachable(request.machine))
            }
            return
        }
        stage = .running
        await watch(refreshed: refreshed)
    }

    private func watch(refreshed: @MainActor () async -> Void) async {
        let deadline = Date.now.addingTimeInterval(11 * 60)
        while Date.now < deadline && !Task.isCancelled {
            try? await Task.sleep(for: .seconds(1))
            do {
                switch try await client.adminProgress(peer: computer, id: request.id) {
                case .running, .pending(_, nil):
                    continue
                case .pending(let left, _):
                    triesLeft = left
                    key.forgetPassword(computer: computer.id)
                    notice = wording.wrongPassword
                    stage = .password
                    await refreshed()
                    return
                case .finished(let code, let timedOut):
                    if timedOut {
                        stage = .done(wording.ranTooLong, ok: false)
                    } else if let code {
                        stage = .done(wording.finished(code), ok: code == 0)
                    } else {
                        stage = .done(wording.noExitCode, ok: false)
                    }
                case .failed(_, let message):
                    stage = .done(message, ok: false)
                case .declined:
                    stage = .done(wording.denied, ok: false)
                case .expired:
                    stage = .done(wording.expired, ok: false)
                }
                await refreshed()
                return
            } catch {
                continue
            }
        }
        stage = .done(wording.lostContact(request.machine), ok: false)
        await refreshed()
    }

    public func decline(refreshed: @MainActor () async -> Void) async {
        try? await client.adminDecline(peer: computer, request: request)
        await refreshed()
    }

    private func fail(_ message: String) {
        notice = message
        stage = .review
    }
}
#endif
