#if os(macOS)
import Foundation
import RightKitEngineClient
import RightKitSystem

/// Asks the owner about a device that wants to pair and about a request to add a computer, one card
/// at a time; a pairing goes before a join request.
@MainActor
public final class DevicePairingFlow {
    public struct Pending: Equatable, Sendable {
        public enum Stage: String, Sendable { case code, confirm }

        public let pairingID: String
        /// Eight digits.
        public let code: String
        /// The code in two halves of four, as it is read out.
        public var groupedCode: String { "\(code.prefix(4)) \(code.dropFirst(4))" }
        public let deviceName: String
        public let platform: String
        public let deviceID: String
        public let keyFingerprint: String
        public let stage: Stage
        public let expiresAtMs: Double

        init?(_ object: [String: Any]?, nowMs: Double) {
            guard let object,
                  let pairingID = object["pairingId"] as? String, !pairingID.isEmpty,
                  let code = object["code"] as? String, code.count == 8, code.allSatisfy(\.isNumber),
                  let deviceName = object["deviceName"] as? String,
                  let platform = object["platform"] as? String,
                  let deviceID = object["deviceId"] as? String,
                  let keyFingerprint = object["keyFingerprint"] as? String,
                  let stage = (object["stage"] as? String).flatMap(Stage.init),
                  let expiresAtMs = (object["expiresAtMs"] as? NSNumber)?.doubleValue,
                  expiresAtMs > nowMs
            else { return nil }
            self.pairingID = pairingID
            self.code = code
            self.deviceName = deviceName
            self.platform = platform
            self.deviceID = deviceID
            self.keyFingerprint = keyFingerprint
            self.stage = stage
            self.expiresAtMs = expiresAtMs
        }
    }

    public struct JoinRequest: Equatable, Sendable {
        public let requestID: String
        public let atMs: Double
        public let expiresAtMs: Double

        init?(_ object: [String: Any]?, nowMs: Double) {
            guard let object,
                  let id = object["requestId"] as? String, !id.isEmpty,
                  let at = (object["atMs"] as? NSNumber)?.doubleValue,
                  let expires = (object["expiresAtMs"] as? NSNumber)?.doubleValue,
                  expires > nowMs
            else { return nil }
            requestID = id
            atMs = at
            expiresAtMs = expires
        }
    }

    public enum Card: Equatable, Sendable {
        case pairing(Pending)
        case join(JoinRequest)
        /// An answer failed, with its code.
        case failed(String)
    }

    public enum Choice: Sendable { case approve, reject, dismiss }

    public struct Timings: Sendable {
        /// The beat, and the least time between two reads, while a pairing is open.
        let open: (beat: TimeInterval, read: TimeInterval)
        let idle: TimeInterval

        public init(openBeat: TimeInterval, openRead: TimeInterval, idle: TimeInterval) {
            open = (openBeat, openRead)
            self.idle = idle
        }
    }

    private let engine: HostEngineLink
    private let timings: Timings
    /// Signs an owner command and answers `status` with `sig` or `reason`.
    private let sign: @MainActor ([String: Any]) async -> [String: String]
    private let slot: RightKitCardSlot<Card>
    private let loop: RightKitPollLoop

    private var pending: Pending?
    private var join: JoinRequest?
    private var failureCode: String?
    private var joinDismissedID: String?
    private var joinBusy = false
    private var sessionOpen = false
    private var lastProbe: Date?
    private var dismissedID: String?

    public init(
        engine: HostEngineLink, timings: Timings,
        sign: @escaping @MainActor ([String: Any]) async -> [String: String],
        blocked: @escaping @MainActor () -> Bool, present: @escaping @MainActor (Card?) -> Bool
    ) {
        self.engine = engine
        self.timings = timings
        self.sign = sign
        slot = RightKitCardSlot(retryAfter: nil, retriesWhenBlocked: false, blocked: blocked, present: present)
        loop = RightKitPollLoop(every: timings.idle, tolerance: timings.idle / 4, mode: .common)
    }

    public func start() {
        guard !loop.isRunning else { return }
        loop.start { [weak self] in self?.tick() }
        probe()
    }

    public func stop() {
        loop.stop()
        loop.setInterval(timings.idle, tolerance: timings.idle / 4)
    }

    public var holdsScreen: Bool { slot.holdsScreen }

    public func slotChanged() { slot.slotChanged() }

    private func probe() {
        guard !loop.isBusy, engine.isAvailable else { return }
        lastProbe = Date()
        loop.run { [weak self] in await self?.refresh() }
    }

    private func tick() {
        redraw()
        let open = sessionOpen || pending != nil
        let beat = open ? timings.open.beat : timings.idle
        loop.setInterval(beat, tolerance: beat / 4)
        let gap = open ? timings.open.read : timings.idle
        if let last = lastProbe, Date().timeIntervalSince(last) < gap { return }
        probe()
    }

    private func refresh() async {
        guard let object = await engine.reply("device.pair.pending") else { return }
        sessionOpen = object["open"] as? Bool ?? false
        if let next = Pending(object["pending"] as? [String: Any], nowMs: Self.nowMs) {
            guard next.pairingID != dismissedID else { return }
            if pending != next {
                pending = next
                failureCode = nil
                showCurrent()
            }
        } else if pending != nil, failureCode == nil {
            clearPending()
        }
        if pending == nil { await refreshJoin() }
    }

    private func refreshJoin() async {
        guard let object = await engine.reply("device.join.request.pending") else { return }
        guard let next = JoinRequest(object["request"] as? [String: Any], nowMs: Self.nowMs),
              next.requestID != joinDismissedID
        else {
            if join != nil, failureCode == nil, !joinBusy { clearJoin() }
            return
        }
        if join != next {
            join = next
            failureCode = nil
            showCurrent()
        }
    }

    private var current: Card? {
        guard pending != nil || join != nil else { return nil }
        if let failureCode { return .failed(failureCode) }
        return pending.map(Card.pairing) ?? join.map(Card.join)
    }

    private func showCurrent() {
        if let current { slot.show(current) }
    }

    private func redraw() {
        if slot.card == nil { showCurrent() } else { slot.redraw() }
    }

    public func choose(_ choice: Choice) {
        guard let pending else {
            if let join { choose(choice, for: join) }
            return
        }
        switch choice {
        case .approve where failureCode == nil && pending.stage == .confirm:
            decide("device.pair.approve", pending)
        case .reject where failureCode == nil:
            decide("device.pair.reject", pending)
        default:
            dismissedID = pending.pairingID
            clearPending()
        }
    }

    private func choose(_ choice: Choice, for request: JoinRequest) {
        if failureCode != nil {
            joinDismissedID = nil
            clearJoin()
        } else if choice == .approve {
            approveJoin(request)
        } else {
            declineJoin(request)
        }
    }

    private func decide(_ method: String, _ answered: Pending) {
        Task { [weak self, engine] in
            var failure: String?
            do {
                _ = try await engine.call(method, params: try JSONSerialization.data(withJSONObject: ["pairingId": answered.pairingID]))
            } catch let error as EngineError {
                failure = error.code
            } catch {
                failure = "unknown"
            }
            guard let self else { return }
            if let failure {
                self.pending = answered
                self.failureCode = failure
                self.showCurrent()
            } else {
                self.dismissedID = answered.pairingID
                self.clearPending()
            }
        }
    }

    private func approveJoin(_ request: JoinRequest) {
        guard !joinBusy else { return }
        joinBusy = true
        Task { [weak self, engine, sign] in
            defer { self?.joinBusy = false }
            do {
                let issued = try await engine.object("device.owner.challenge", ["op": "join"])
                guard let challenge = issued["challenge"] as? String, let who = issued["client"] as? String else {
                    self?.joinFailed(request, "unavailable")
                    return
                }
                var command: [String: Any] = ["op": "join", "challenge": challenge, "client": who]
                if let admit = issued["admit"] { command["admit"] = admit }
                let signed = await sign(command)
                guard signed["status"] == "signed", let text = signed["sig"],
                      let sig = try? JSONSerialization.jsonObject(with: Data(text.utf8)) else {
                    self?.joinFailed(request, signed["reason"] ?? "unavailable")
                    return
                }
                let body = try JSONSerialization.data(withJSONObject: [
                    "requestId": request.requestID, "challenge": challenge, "sig": sig,
                ])
                _ = try await engine.call("device.join.create", params: body)
                self?.joinDismissedID = request.requestID
                self?.clearJoin()
            } catch let error as EngineError {
                self?.joinFailed(request, error.code)
            } catch {
                self?.joinFailed(request, "unknown")
            }
        }
    }

    private func declineJoin(_ request: JoinRequest) {
        joinDismissedID = request.requestID
        clearJoin()
        let id = request.requestID
        Task { [engine] in _ = await engine.value("device.join.request.deny", ["requestId": id]) }
    }

    private func joinFailed(_ request: JoinRequest, _ code: String) {
        join = request
        failureCode = code
        showCurrent()
    }

    private func clearJoin() {
        guard join != nil else { return }
        join = nil
        failureCode = nil
        slot.withdraw()
    }

    private func clearPending() {
        guard pending != nil else { return }
        pending = nil
        failureCode = nil
        slot.withdraw()
    }

    private static var nowMs: Double { Date().timeIntervalSince1970 * 1000 }
}
#endif
