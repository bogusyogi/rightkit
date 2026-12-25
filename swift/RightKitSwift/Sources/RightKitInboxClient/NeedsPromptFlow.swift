#if os(macOS)
import Foundation
import RightKitApprovals
import RightKitEngineClient
import RightKitSystem

/// Puts the next approval, or else the next open request, up as a card for a while. A card that was
/// answered or timed out does not come back.
@MainActor
public final class NeedsPromptFlow {
    public enum Card: Equatable, Sendable {
        /// `narrow` approvals can only be allowed once.
        case approval(id: String, digest: String, summary: String, narrow: Bool)
        /// `kind` is nil for a kind this version does not know.
        case need(id: String, revision: Int64, kind: NeedsKind?, purpose: String)

        var key: String {
            switch self {
            case .approval(let id, let digest, _, _): return "approval:\(id):\(digest)"
            case .need(let id, let revision, _, _): return "need:\(id):\(revision)"
            }
        }
    }

    public enum Choice: Sendable { case once, conversation, deny, open, other }

    private let engine: HostEngineLink
    private let signer: any OwnerApprovalSigning.Type
    private let shownFor: TimeInterval
    private let mutedMax: Int
    private let enabled: @MainActor () -> Bool
    private let signReason: @MainActor () -> String
    private let openInbox: @MainActor () -> Void
    private let slot: RightKitCardSlot<Card>
    private let loop: RightKitPollLoop
    private var shownAt = Date.distantPast
    private var muted: [String] = []
    private var needsInert = false
    private var approvalsInert = false

    public init(
        engine: HostEngineLink, signer: any OwnerApprovalSigning.Type, interval: TimeInterval,
        shownFor: TimeInterval, mutedMax: Int, enabled: @escaping @MainActor () -> Bool,
        signReason: @escaping @MainActor () -> String, openInbox: @escaping @MainActor () -> Void,
        present: @escaping @MainActor (Card?) -> Bool
    ) {
        self.engine = engine
        self.signer = signer
        self.shownFor = shownFor
        self.mutedMax = mutedMax
        self.enabled = enabled
        self.signReason = signReason
        self.openInbox = openInbox
        slot = RightKitCardSlot(retryAfter: nil, retriesWhenBlocked: false, blocked: { false }, present: present)
        loop = RightKitPollLoop(every: interval, tolerance: interval / 4)
    }

    public func start() {
        loop.start { [weak self] in self?.probe() }
    }

    public func stop() {
        loop.stop()
        slot.withdraw()
    }

    public var holdsScreen: Bool { slot.holdsScreen }

    /// Something else took the place: the card is forgotten and read again later.
    public func slotChanged() {
        slot.slotChanged()
        slot.withdraw()
    }

    public func choose(_ choice: Choice) {
        guard let current = slot.card else { return }
        slotChanged()
        mute(current.key)
        switch current {
        case .approval(let id, let digest, _, let narrow):
            switch choice {
            case .deny:
                Task { [engine] in
                    _ = await engine.value("approval.answer", ["id": id, "digest": digest, "answer": "deny"])
                }
            case .once: approve(id: id, digest: digest, answer: "once")
            case .conversation: approve(id: id, digest: digest, answer: narrow ? "once" : "conversation")
            case .open, .other: return
            }
        case .need:
            if choice == .open { openInbox() }
        }
    }

    private func mute(_ key: String) {
        muted.append(key)
        if muted.count > mutedMax { muted.removeFirst(muted.count - mutedMax) }
    }

    private func probe() {
        guard enabled(), engine.isAvailable else {
            needsInert = false
            approvalsInert = false
            return
        }
        if let held = slot.card {
            guard Date().timeIntervalSince(shownAt) >= shownFor else { return }
            mute(held.key)
            slot.withdraw()
            return
        }
        loop.run { [weak self] in await self?.poll() }
    }

    private func poll() async {
        if !approvalsInert {
            if let reply = await engine.reply("approval.list") {
                for row in reply["approvals"] as? [[String: Any]] ?? [] {
                    guard let id = row["id"] as? String, let digest = row["digest"] as? String, !digest.isEmpty else { continue }
                    let narrow = !(row["answers"] as? [String] ?? []).contains("conversation")
                    let card = Card.approval(id: id, digest: digest, summary: row["summary"] as? String ?? "", narrow: narrow)
                    if muted.contains(card.key) { continue }
                    show(card)
                    return
                }
            } else {
                approvalsInert = true
            }
        }
        guard !needsInert else { return }
        guard let reply = await engine.reply("needs.list") else {
            needsInert = true
            return
        }
        for row in reply["requests"] as? [[String: Any]] ?? [] {
            guard let id = row["request_id"] as? String else { continue }
            let card = Card.need(id: id, revision: EngineWire.number(row["revision"]) ?? 0,
                                 kind: (row["kind"] as? String).flatMap(NeedsKind.init), purpose: row["purpose"] as? String ?? "")
            if muted.contains(card.key) { continue }
            show(card)
            return
        }
    }

    private func show(_ card: Card) {
        slot.show(card)
        shownAt = Date()
        if !slot.holdsScreen { slot.withdraw() }
    }

    private func approve(id: String, digest: String, answer: String) {
        Task { [weak self] in
            guard let self else { return }
            guard self.signer.available, let client = await self.client(of: id) else {
                self.openInbox()
                return
            }
            do {
                let sig = try await self.signer.signApproval(
                    id: id, digest: digest, client: client, reason: self.signReason())
                let body: [String: Any] = ["id": id, "digest": digest, "answer": answer, "method": "sig", "sig": sig]
                _ = try await self.engine.call("approval.answer", params: try JSONSerialization.data(withJSONObject: body))
            } catch OwnerApprovalFailure.cancelled {
            } catch {
                self.openInbox()
            }
        }
    }

    private func client(of id: String) async -> String? {
        let rows = await engine.reply("remote.approvals.pending")?["items"] as? [[String: Any]]
        return rows?.first { $0["id"] as? String == id }?["client"] as? String
    }
}
#endif
