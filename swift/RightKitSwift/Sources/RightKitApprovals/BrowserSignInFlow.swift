#if os(macOS)
import CryptoKit
import Foundation
import RightKitEngineClient
import RightKitSystem

/// Asks the owner about agents that want to sign in to a site on this or a paired computer, and
/// points at sessions that wait for the owner's own sign-in. Sessions go before requests.
@MainActor
public final class BrowserSignInFlow {
    public struct Device: Equatable, Sendable {
        public let id: String
        public let name: String

        public init(id: String, name: String) {
            self.id = id
            self.name = name
        }
    }

    public struct Request: Sendable {
        public let id: String
        public let device: Device
        public let sites: [String]
        public let chat: String
        public let reason: String
        /// The computer's own name and the session length, as a same-computer signature binds them.
        var computer: String? = nil
        var minutes: UInt64? = nil

        fileprivate var key: String { "\(device.id)/\(id)" }
    }

    public struct Session: Sendable {
        public let id: String
        public let device: Device
        public let sites: [String]
        public let chat: String

        fileprivate var key: String { "\(device.id)/\(id)" }
    }

    public enum Card: Equatable, Sendable {
        case session(Session)
        case request(Request)

        // Everything a signature binds is part of a request's card, so a changed request is shown again.
        private var key: String {
            switch self {
            case .session(let session): return "session:\(session.key)"
            case .request(let request):
                let fields = [request.key, request.chat, request.reason, request.computer ?? "",
                              "\(request.minutes ?? 0)"] + request.sites
                return "request:\(fields)"
            }
        }

        public static func == (one: Card, other: Card) -> Bool { one.key == other.key }
    }

    public enum Choice: Sendable {
        case open(String)
        case approve(String)
        case deny(String)
    }

    private let engine: HostEngineLink
    private let signer: any OwnerApprovalSigning.Type
    private let localDevice: Device
    private let enabled: @MainActor () -> Bool
    private let signReason: @MainActor (Request) -> String
    private let openLiveView: @MainActor () -> Void
    private let slot: RightKitCardSlot<Card>
    private let loop: RightKitPollLoop

    private var requests: [Request] = []
    private var sessions: [Session] = []
    private var busyIDs: Set<String> = []
    private var answered: Set<String> = []

    public init(
        engine: HostEngineLink, signer: any OwnerApprovalSigning.Type, interval: TimeInterval, localDevice: Device,
        enabled: @escaping @MainActor () -> Bool, signReason: @escaping @MainActor (Request) -> String,
        openLiveView: @escaping @MainActor () -> Void, present: @escaping @MainActor (Card?) -> Bool
    ) {
        self.engine = engine
        self.signer = signer
        self.localDevice = localDevice
        self.enabled = enabled
        self.signReason = signReason
        self.openLiveView = openLiveView
        slot = RightKitCardSlot(retryAfter: nil, retriesWhenBlocked: false, blocked: { false }, present: present)
        loop = RightKitPollLoop(every: interval, tolerance: interval / 5)
    }

    public func start() {
        loop.start { [weak self] in self?.probe() }
        probe()
    }

    public func stop() {
        loop.stop()
        drop()
    }

    public var holdsScreen: Bool { slot.holdsScreen }

    public func slotChanged() { slot.slotChanged() }

    public func choose(_ choice: Choice) {
        switch choice {
        case .open(let id):
            if let session = shownSession(id) { answered.insert(session.key) }
            openLiveView()
        case .approve(let id):
            guard let request = shownRequest(id) else { return }
            answer(request, approve: true)
        case .deny(let id):
            guard let request = shownRequest(id) else { return }
            answer(request, approve: false)
        }
        presentCurrent()
    }

    /// Two computers can use one id, so the card that was shown says which is meant.
    private func shownRequest(_ id: String) -> Request? {
        if case .request(let request)? = slot.card, request.id == id { return request }
        return requests.first { $0.id == id }
    }

    private func shownSession(_ id: String) -> Session? {
        if case .session(let session)? = slot.card, session.id == id { return session }
        return sessions.first { $0.id == id }
    }

    private func drop() {
        requests = []
        sessions = []
        slot.withdraw()
    }

    private func probe() {
        guard enabled() else {
            drop()
            return
        }
        guard engine.isAvailable else { return }
        loop.run { [weak self] in await self?.refresh() }
    }

    private func refresh() async {
        let devices = await pairedDevices()
        let nowMs = Date().timeIntervalSince1970 * 1000
        var pending: [Request] = []
        var live: [Session] = []
        for device in devices {
            for row in await rows("browser.remote.pending", device: device.id) {
                guard let id = row["id"] as? String, !id.isEmpty,
                      let sites = row["sites"] as? [String], !sites.isEmpty else { continue }
                if let expires = (row["expires_ms"] as? NSNumber)?.doubleValue, expires > 0, expires <= nowMs { continue }
                pending.append(Request(id: id, device: device, sites: sites,
                                       chat: row["chat"] as? String ?? "",
                                       reason: row["reason"] as? String ?? "",
                                       computer: row["device"] as? String,
                                       minutes: (row["minutes"] as? NSNumber)?.uint64Value))
            }
            for row in await rows("browser.remote.sessions", device: device.id) {
                guard row["state"] as? String == "needs-owner",
                      let id = row["session"] as? String, !id.isEmpty else { continue }
                live.append(Session(id: id, device: device, sites: row["sites"] as? [String] ?? [],
                                    chat: row["chat"] as? String ?? ""))
            }
        }
        requests = pending.filter { !answered.contains($0.key) }
        sessions = live.filter { !answered.contains($0.key) }
        presentCurrent()
    }

    private func nextCard() -> Card? {
        if let session = sessions.first(where: { !answered.contains($0.key) }) { return .session(session) }
        if let request = requests.first(where: { !busyIDs.contains($0.key) && !answered.contains($0.key) }) {
            return .request(request)
        }
        return nil
    }

    private func presentCurrent() {
        guard let card = nextCard() else {
            slot.withdraw()
            return
        }
        if slot.holdsScreen, slot.card == card { return }
        slot.show(card)
    }

    private func answer(_ request: Request, approve: Bool) {
        busyIDs.insert(request.key)
        Task { [weak self] in
            guard let self else { return }
            let done = await self.decide(request, approve: approve)
            self.busyIDs.remove(request.key)
            if done {
                self.answered.insert(request.key)
                self.requests.removeAll { $0.key == request.key }
            }
            self.presentCurrent()
        }
    }

    /// Whether what the engine asks to have signed is the shown request. The action is hashed here from
    /// what the card shows: the two texts are `browser_message` (a paired computer) and
    /// `browser_message_v2` (this one) of `rightkit-owner-approvals`.
    nonisolated static func signs(_ sign: [String: Any], _ request: Request, nonce: String) -> Bool {
        guard sign["request"] as? String == request.id, sign["nonce"] as? String == nonce,
              let action = sign["action"] as? String else { return false }
        let head = "\(request.id)\n\(request.sites.joined(separator: ","))\n\(request.chat)"
        var texts = ["pulse.browser.v1\n\(head)\n\(nonce)"]
        if let computer = request.computer, let minutes = request.minutes {
            // This flow never asks to share page content, so that flag is 0.
            texts.append("pulse.browser.v2\n\(head)\n\(request.reason)\n\(computer)\n\(minutes)\n0\n\(nonce)")
        }
        return texts.contains { ApprovalDigest.hex(SHA256.hash(data: Data($0.utf8))) == action }
    }

    private func decide(_ request: Request, approve: Bool) async -> Bool {
        let device = request.device.id
        guard approve else {
            return await engine.value("browser.remote.deny", ["device": device, "id": request.id]) != nil
        }
        guard let challenge = await engine.reply("browser.remote.challenge", ["device": device, "id": request.id]),
              let nonce = challenge["nonce"] as? String, !nonce.isEmpty,
              let toSign = challenge["sign"] as? [String: Any],
              Self.signs(toSign, request, nonce: nonce),
              let sig = try? await signer.signBrowser(sign: toSign, reason: signReason(request))
        else { return false }
        return await engine.reply("browser.remote.approve",
                                  ["device": device, "id": request.id, "nonce": nonce, "sig": sig]) != nil
    }

    private func pairedDevices() async -> [Device] {
        guard let answer = await engine.reply("device.list"), let rows = answer["devices"] as? [[String: Any]] else { return [localDevice] }
        return [localDevice] + rows.compactMap { row in
            guard let id = row["deviceId"] as? String, !id.isEmpty, row["state"] as? String != "revoked" else { return nil }
            let name = (row["name"] as? String)?.trimmingCharacters(in: .whitespaces) ?? ""
            return Device(id: id, name: name.isEmpty ? id : name)
        }
    }

    private func rows(_ method: String, device: String) async -> [[String: Any]] {
        guard let value = await engine.value(method, ["device": device]) else { return [] }
        if let list = value as? [[String: Any]] { return list }
        guard let wrapped = value as? [String: Any] else { return [] }
        return (wrapped["items"] as? [[String: Any]]) ?? (wrapped["requests"] as? [[String: Any]])
            ?? (wrapped["sessions"] as? [[String: Any]]) ?? []
    }
}
#endif
