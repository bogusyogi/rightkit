#if os(macOS)
import Combine
import Foundation
import RightKitCredentials
import RightKitEngineClient

/// Which owner checks the owner allows.
public enum OwnerCheckPolicy: String, Sendable {
    case both, hello, pin

    /// The stored choice, else the host's default, else `both`.
    public static func stored(_ value: String?, default fallback: String) -> OwnerCheckPolicy {
        value.flatMap(OwnerCheckPolicy.init) ?? OwnerCheckPolicy(rawValue: fallback) ?? .both
    }
}

/// What the prompt has to say about a way of unlocking that is missing. The host words each one.
public enum OwnerUnlockHint: Equatable, Sendable {
    /// Only the system check is allowed here and it is not available.
    case systemOnlyUnavailable
    /// No PIN and no key: a PIN has to be set first.
    case needsPinToUnlock
    /// The key works; a PIN could be set as well.
    case pinAlsoAllowed

    static func of(helloOnly: Bool, keyAvailable: Bool, pinSet: Bool?,
                   policy: OwnerCheckPolicy) -> OwnerUnlockHint? {
        if helloOnly && !keyAvailable { return .systemOnlyUnavailable }
        guard pinSet == false else { return nil }
        if !keyAvailable { return .needsPinToUnlock }
        return policy == .both ? .pinAlsoAllowed : nil
    }
}

/// Why an unlock step did not go through. The host words each one.
public enum OwnerUnlockProblem: Equatable, Sendable {
    case refused(EngineError)
    /// The PIN is wanted once, to enrol the key.
    case needsPin
    case signFailed(systemOnly: Bool)
    case cannotConfirmHere
    case recoveryNotStarted
    case recoveryCancelled
    case engineUnreachable
}

/// The unlock prompt: which request is up, the owner's key or PIN as the answer, and the PIN reset.
@MainActor
public final class OwnerUnlockModel: ObservableObject {
    public struct Host {
        let engine: HostEngineLink
        let signer: any OwnerApprovalSigning.Type
        let policy: @MainActor () -> OwnerCheckPolicy
        let unlockReason: @MainActor (ChatUnlockRequest) -> String
        let resetReason: @MainActor () -> String
        let setVisible: @MainActor (Bool) -> Void

        public init(
            engine: HostEngineLink, signer: any OwnerApprovalSigning.Type,
            policy: @escaping @MainActor () -> OwnerCheckPolicy,
            unlockReason: @escaping @MainActor (ChatUnlockRequest) -> String,
            resetReason: @escaping @MainActor () -> String,
            setVisible: @escaping @MainActor (Bool) -> Void
        ) {
            self.engine = engine
            self.signer = signer
            self.policy = policy
            self.unlockReason = unlockReason
            self.resetReason = resetReason
            self.setVisible = setVisible
        }
    }

    private struct RecoveryNotStarted: Error {}

    @Published public private(set) var request: ChatUnlockRequest?
    @Published public private(set) var pinSet: Bool?
    @Published public private(set) var osAvailable = false
    @Published public private(set) var keyAvailable = false
    @Published public var showPin = false
    @Published public var pin = ""
    @Published public private(set) var problem: OwnerUnlockProblem?
    @Published public private(set) var busy = false
    @Published public private(set) var resetting = false
    @Published public var newPin = ""
    @Published public private(set) var enrollNeeded = false
    @Published public private(set) var ownerCheck: OwnerCheckPolicy
    @Published public private(set) var ownerKeyEnrolled = false

    public var helloOnly: Bool { ownerCheck == .hello && ownerKeyEnrolled }
    public var pinOnly: Bool { ownerCheck == .pin && pinSet == true }
    public var offersSystem: Bool { keyAvailable && !pinOnly }
    public var offersPin: Bool { pinSet == true && !helloOnly }
    /// The PIN field is up: asked for, and either allowed or wanted once to enrol the key.
    public var showsPinField: Bool {
        Self.showsPinField(showPin: showPin, helloOnly: helloOnly, enrollNeeded: enrollNeeded)
    }
    /// Whether to offer opening the PIN field.
    public var offersPinEntry: Bool { Self.offersPinEntry(offersPin: offersPin, showPin: showPin) }
    public var offersPinReset: Bool {
        Self.offersPinReset(osAvailable: osAvailable, resetting: resetting, helloOnly: helloOnly)
    }
    public var hint: OwnerUnlockHint? {
        OwnerUnlockHint.of(helloOnly: helloOnly, keyAvailable: keyAvailable, pinSet: pinSet, policy: ownerCheck)
    }

    nonisolated static func showsPinField(showPin: Bool, helloOnly: Bool, enrollNeeded: Bool) -> Bool {
        showPin && (!helloOnly || enrollNeeded)
    }

    nonisolated static func offersPinEntry(offersPin: Bool, showPin: Bool) -> Bool {
        offersPin && !showPin
    }

    nonisolated static func offersPinReset(osAvailable: Bool, resetting: Bool, helloOnly: Bool) -> Bool {
        osAvailable && !resetting && !helloOnly
    }

    private let host: Host
    private var closed: Set<String> = []

    public init(host: Host) {
        self.host = host
        ownerCheck = host.policy()
    }

    /// Shows the first waiting request that was not closed here, or takes the prompt down.
    public func update(_ requests: [ChatUnlockRequest]) {
        closed.formIntersection(Set(requests.map(\.id)))
        guard let next = requests.first(where: { !closed.contains($0.id) }) else {
            dismiss()
            return
        }
        if request?.id != next.id || request?.digest != next.digest {
            resetEntry()
            problem = nil
        }
        request = next
        osAvailable = UserVerification.isAvailable()
        keyAvailable = host.signer.available
        ownerCheck = host.policy()
        host.setVisible(true)
        Task { await refreshPinStatus() }
    }

    private func dismiss() {
        request = nil
        resetEntry()
        problem = nil
        host.setVisible(false)
    }

    public func close() {
        if let id = request?.id { closed.insert(id) }
        dismiss()
    }

    private func resetEntry() {
        enrollNeeded = false
        resetting = false
        newPin = ""
        pin = ""
        showPin = false
        busy = false
    }

    public func deny() {
        guard let request, !busy else { return }
        send(request, approve: false, method: nil, pin: nil, sig: nil)
    }

    public func unlockWithSystem(enrollPin: String? = nil) {
        guard let request, !busy else { return }
        guard host.signer.available else {
            keyAvailable = false
            return
        }
        busy = true
        problem = nil
        let reason = host.unlockReason(request)
        let signer = host.signer
        Task { [weak self] in
            var failure: OwnerUnlockProblem?
            var signature: [String: Any]?
            do {
                signature = try await signer.signUnlock(request: request, reason: reason, enrollPin: enrollPin)
            } catch let error as EngineError {
                failure = .refused(error)
            } catch OwnerApprovalFailure.needsPin {
                self?.enrollNeeded = true
                self?.showPin = true
                failure = .needsPin
            } catch OwnerApprovalFailure.cancelled {
            } catch {
                self?.keyAvailable = signer.available
                failure = .signFailed(systemOnly: self?.helloOnly == true)
            }
            guard let self else { return }
            self.busy = false
            if let failure { self.problem = failure }
            if let signature { self.send(request, approve: true, method: "sig", pin: nil, sig: signature) }
        }
    }

    public func beginPinReset() {
        guard !busy else { return }
        guard UserVerification.isAvailable() else {
            problem = .cannotConfirmHere
            return
        }
        busy = true
        problem = nil
        let reason = host.resetReason()
        Task { [weak self] in
            let outcome = await UserVerification.verify(reason: reason)
            guard let self else { return }
            self.busy = false
            self.resetting = outcome == .verified
        }
    }

    public func submitPinReset(repair: Bool) {
        guard resetting, !busy else { return }
        let typed = newPin
        newPin = ""
        guard repair || !typed.isEmpty else { return }
        busy = true
        problem = nil
        let knownPin = (repair && typed.isEmpty) ? pin : ""
        pin = ""
        let host = host
        Task { [weak self] in
            var failure: OwnerUnlockProblem?
            do {
                var params: [String: Any] = ["repair": repair]
                if !typed.isEmpty { params["pin"] = typed }
                if repair && typed.isEmpty && !knownPin.isEmpty {
                    params["currentPin"] = knownPin
                } else {
                    let issued = try await host.engine.call("remote.security.recover.challenge", params: Data("{}".utf8))
                    guard let object = (try? JSONSerialization.jsonObject(with: issued)) as? [String: Any],
                          let challenge = object["challenge"] as? String,
                          let client = object["client"] as? String
                    else { throw RecoveryNotStarted() }
                    params["challenge"] = challenge
                    params["sig"] = try await host.signer.signRecover(
                        challenge: challenge, client: client, repair: repair, newPin: typed)
                }
                let body = try JSONSerialization.data(withJSONObject: params)
                _ = try await host.engine.call("remote.security.recover", params: body)
            } catch let error as EngineError {
                failure = .refused(error)
            } catch is RecoveryNotStarted {
                failure = .recoveryNotStarted
            } catch OwnerApprovalFailure.cancelled {
                failure = .recoveryCancelled
            } catch {
                failure = .engineUnreachable
            }
            guard let self else { return }
            self.busy = false
            if let failure {
                self.problem = failure
            } else {
                self.resetting = false
                self.pinSet = self.pinSet == true || !typed.isEmpty
                await self.refreshPinStatus()
            }
        }
    }

    public func submitPin() {
        guard let request, !busy else { return }
        let typed = pin
        pin = ""
        guard !typed.isEmpty else { return }
        if enrollNeeded {
            enrollNeeded = false
            unlockWithSystem(enrollPin: typed)
            return
        }
        send(request, approve: true, method: "pin", pin: typed, sig: nil)
    }

    private func send(_ request: ChatUnlockRequest, approve: Bool, method: String?, pin: String?, sig: [String: Any]?) {
        busy = true
        problem = nil
        var params: [String: Any] = ["id": request.id, "approve": approve, "digest": request.digest]
        if let method { params["method"] = method }
        if let pin { params["pin"] = pin }
        if let sig { params["sig"] = sig }
        let body = try? JSONSerialization.data(withJSONObject: params)
        let engine = host.engine
        Task { [weak self] in
            var failure: OwnerUnlockProblem?
            do {
                guard let body else { throw OwnerApprovalFailure.unavailable }
                _ = try await engine.call("remote.unlock.decide", params: body)
            } catch let error as EngineError {
                failure = .refused(error)
            } catch {
                failure = .engineUnreachable
            }
            guard let self else { return }
            self.busy = false
            if let failure {
                self.problem = failure
            } else if self.request?.id == request.id {
                self.dismiss()
            }
        }
    }

    private func refreshPinStatus() async {
        guard let status = await host.engine.reply("remote.unlock.pin.status"),
              let set = status["set"] as? Bool
        else { return }
        pinSet = set
        if let status = await host.engine.reply("remote.owner.key.status") {
            ownerKeyEnrolled = (status["ownerCheck"] as? [String: Any])?["enrolled"] as? Bool == true
        }
        if pinOnly && !showPin { showPin = true }
    }
}
#endif
