import Foundation
import Observation

/// The calls one open chat makes.
public protocol ChatThreadClient: Sendable {
    func chats(peer: Peer) async throws -> [ChatSummary]
    func page(peer: Peer, chat: String, limit: Int, sinceMs: UInt64?) async throws -> ChatPage
    func send(peer: Peer, chat: String, text: String) async throws -> SendReceipt
}

extension MeshChatClient: ChatThreadClient {}

/// The sentences an open chat shows. The host supplies every one of them.
public struct ChatThreadWording: Sendable {
    public let unreadable: String
    public let couldNotReach: @Sendable (_ computerName: String) -> String

    public init(unreadable: String, couldNotReach: @escaping @Sendable (_ computerName: String) -> String) {
        self.unreadable = unreadable
        self.couldNotReach = couldNotReach
    }
}

/// The host's reply notifications, as an open chat tells them what it has seen and sent.
public struct ChatReplyTracking {
    public let newestReplyKey: @MainActor (_ turns: [ChatMessage]) -> String?
    public let markSeen: @MainActor (_ key: String?) -> Void
    public let recordSend: @MainActor (_ peer: Peer, _ title: String, _ baseline: String?) async -> Void

    public init(
        newestReplyKey: @escaping @MainActor (_ turns: [ChatMessage]) -> String?,
        markSeen: @escaping @MainActor (_ key: String?) -> Void,
        recordSend: @escaping @MainActor (_ peer: Peer, _ title: String, _ baseline: String?) async -> Void
    ) {
        self.newestReplyKey = newestReplyKey
        self.markSeen = markSeen
        self.recordSend = recordSend
    }
}

/// A message typed here that the chat does not show yet.
public struct ChatOutgoing: Identifiable {
    public enum Stage { case sending, done(SendReceipt), failed(String) }

    public let id = UUID()
    public let text: String
    public let date = Date.now
    public fileprivate(set) var state: Stage = .sending
    /// The ids of my turns that already existed when this message was sent. Only a turn outside this set can settle it.
    fileprivate(set) var known: Set<String> = []

    public var canRetry: Bool {
        if case .failed = state { return true }
        if case .done(let receipt) = state { return receipt.didNotArrive }
        return false
    }
}

/// One open chat: its turns, what is on the way out and the calls that keep both current.
@MainActor @Observable
public final class ChatThread {
    public private(set) var turns: [ChatMessage] = []
    public private(set) var outgoing: [ChatOutgoing] = []
    private var receipts: [String: SendReceipt] = [:]
    public private(set) var loadFailure: String?
    public private(set) var loaded = false
    public private(set) var truncated = false
    public var draft = ""
    public private(set) var sends = 0
    private var replying: Replying?
    private var working: Bool?
    private var listedTitle: String?
    private var busyStale = false
    private var loads = 0

    private let client: any ChatThreadClient
    private let chat: ChatSummary
    private let feed: ComputerFeed
    private let wording: ChatThreadWording
    private let tracking: ChatReplyTracking

    public init(
        client: any ChatThreadClient, chat: ChatSummary, feed: ComputerFeed, wording: ChatThreadWording,
        tracking: ChatReplyTracking
    ) {
        self.client = client
        self.chat = chat
        self.feed = feed
        self.wording = wording
        self.tracking = tracking
    }

    public var title: String { listedTitle ?? chat.title }
    public var isWorking: Bool { !busyUnknown && (working ?? chat.busy) }
    public var busyUnknown: Bool { busyStale || !feed.path.mayReach }
    public var isReplying: Bool { replying != nil }
    public var trimmed: String { draft.trimmingCharacters(in: .whitespacesAndNewlines) }
    public var canSend: Bool { !trimmed.isEmpty && feed.path.mayReach }
    public var isEmpty: Bool { loaded && turns.isEmpty && outgoing.isEmpty }
    private var computerName: String { feed.peer.name }

    private struct Replying {
        let baseline: String?
        let since: Date
    }

    public func load() async {
        do {
            let fresh = try await fetchTurns()
            if fresh != turns { turns = fresh }
            loadFailure = nil
            settleOutgoing()
            let newest = tracking.newestReplyKey(fresh)
            tracking.markSeen(newest)
            if let replying, newest != replying.baseline || Date.now.timeIntervalSince(replying.since) > 180 {
                self.replying = nil
            }
        } catch {
            loadFailure = (error as? ChatError)?.message ?? wording.unreadable
        }
        loads += 1
        if loads % 3 == 1 || busyStale {
            if let rows = try? await client.chats(peer: feed.peer), let row = rows.first(where: { $0.id == chat.id }) {
                working = row.busy
                listedTitle = row.title
                busyStale = false
            } else {
                busyStale = true
            }
        }
        loaded = true
        if let replying, Date.now.timeIntervalSince(replying.since) > 180 { self.replying = nil }
    }

    /// How often an open thread is read again: sooner while a live turn is followed.
    public static func watchInterval(live: Bool) -> Duration { .seconds(live ? 3 : 8) }

    /// Loads until cancelled, at `watchInterval`. `live` is asked before each wait.
    public func follow(live: @MainActor () -> Bool) async {
        await watch(every: { Self.watchInterval(live: live()) })
    }

    /// Loads until cancelled. `interval` is asked before each wait.
    public func watch(every interval: @MainActor () -> Duration) async {
        while !Task.isCancelled {
            await load()
            try? await Task.sleep(for: interval())
        }
    }

    private func fetchTurns() async throws -> [ChatMessage] {
        let stamps = turns.compactMap(\.tsMs)
        let since = stamps.count == turns.count ? stamps.max() : nil
        if let since {
            let page = try await client.page(peer: feed.peer, chat: chat.id, limit: 50, sinceMs: since)
            if page.incremental, !page.gap {
                let held = turns.filter { ($0.tsMs ?? 0) < since }
                let merged = held + page.turns
                if merged.count > 50 { truncated = true }
                return Array(merged.suffix(50))
            }
            if !page.incremental { truncated = page.truncated || page.turns.count >= 50; return page.turns }
        }
        let page = try await client.page(peer: feed.peer, chat: chat.id, limit: 50, sinceMs: nil)
        truncated = page.truncated || page.turns.count >= 50
        return page.turns
    }

    private func settleOutgoing() {
        // An identical turn that was already here when the message was sent does not settle it.
        func arrived(_ item: ChatOutgoing) -> Bool {
            turns.contains { $0.fromMe && $0.text == item.text && !item.known.contains($0.id) }
        }
        for item in outgoing where arrived(item) {
            if case .done(let receipt) = item.state { receipts[item.text] = receipt }
        }
        outgoing.removeAll { item in
            if case .done = item.state { return arrived(item) }
            return false
        }
    }

    /// The receipt to show under a turn: only the newest of my turns with that text carries it.
    public func receipt(for turn: ChatMessage) -> SendReceipt? {
        guard turn.fromMe, let receipt = receipts[turn.text],
              turns.last(where: { $0.fromMe && $0.text == turn.text })?.id == turn.id else { return nil }
        return receipt
    }

    public func send() async {
        let text = trimmed
        guard canSend else { return }
        let item = ChatOutgoing(text: text, known: Set(turns.filter(\.fromMe).map(\.id)))
        outgoing.append(item)
        draft = ""
        sends += 1
        await deliver(item.id)
    }

    public func deliver(_ id: UUID) async {
        guard let index = outgoing.firstIndex(where: { $0.id == id }) else { return }
        let text = outgoing[index].text
        outgoing[index].state = .sending
        do {
            let receipt = try await client.send(peer: feed.peer, chat: chat.id, text: text)
            update(id) { $0.state = .done(receipt) }
            let baseline = tracking.newestReplyKey(turns)
            if !receipt.didNotArrive {
                replying = Replying(baseline: baseline, since: .now)
                await tracking.recordSend(feed.peer, title, baseline)
            }
            await load()
        } catch {
            let sentence = (error as? ChatError)?.message ?? wording.couldNotReach(computerName)
            update(id) { $0.state = .failed(sentence) }
        }
    }

    private func update(_ id: UUID, _ change: (inout ChatOutgoing) -> Void) {
        guard let index = outgoing.firstIndex(where: { $0.id == id }) else { return }
        change(&outgoing[index])
    }
}
