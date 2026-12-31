import Foundation
import Observation

/// Where the path to a paired computer stands. The host supplies the words and colours.
public enum ComputerPath: Sendable, Equatable {
    case unknown
    case connecting
    case nearby
    case direct
    case relayed
    case online
    case offline

    public var mayReach: Bool { self != .offline }

    public var isFromMesh: Bool {
        switch self {
        case .connecting, .nearby, .direct, .relayed: true
        case .unknown, .online, .offline: false
        }
    }
}

extension MeshChatClient {
    /// The path to a computer, followed until the stream or its reader ends.
    public nonisolated func paths(of computer: Peer) -> AsyncStream<ComputerPath> {
        AsyncStream { continuation in
            let task = Task {
                for await state in await self.pathStates(of: computer) {
                    switch state {
                    case .nearby: continuation.yield(.nearby)
                    case .direct: continuation.yield(.direct)
                    case .relayed: continuation.yield(.relayed)
                    case .connecting: continuation.yield(.connecting)
                    case .offline: continuation.yield(.offline)
                    }
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
}

/// The calls the computer list and its feeds make.
public protocol ComputerClient: BrowserMeshClient {
    func beginPairing(qr: String) async throws -> PairingStep
    func completePairing(id: String, code: String) async throws -> Peer
    func cancelPairing(id: String) async
    func peers() async -> [Peer]
    func peersFailure() async -> String?
    func resumeFailure() async -> String?
    func unpair(peer: Peer) async
    func syncCircle(peer: Peer) async -> Bool
    func chats(peer: Peer) async throws -> [ChatSummary]
    func claudeAccounts(peer: Peer) async -> [String: String]
    func claudeUsage(peer: Peer) async -> [ClaudeAccountUsage]
    func messages(peer: Peer, chat: String, limit: Int) async throws -> [ChatMessage]
    func receivedItems(peer: Peer) async throws -> [ReceivedItem]
    func takeReceived(peer: Peer, item: ReceivedItem, into file: URL) async throws
    func acknowledgeReceived(peer: Peer, item: ReceivedItem) async throws
    func adminQueue(peer: Peer) async throws -> AdminQueue
    func spotCurrent(peer: Peer) async throws -> SpotTakeover?
    func renewActivityLease(peer: Peer) async
    func offered(peer: Peer) async -> ComputerOffer
}

extension ComputerClient {
    public func offered(peer: Peer) async -> ComputerOffer { ComputerOffer() }
}

extension MeshChatClient: ComputerClient {}

/// The words the computer list shows.
public struct ComputerListWording: Sendable {
    public let pickupFailed: String
    public let pairingFailed: @Sendable (_ reason: String) -> String

    public init(pickupFailed: String, pairingFailed: @escaping @Sendable (String) -> String) {
        self.pickupFailed = pickupFailed
        self.pairingFailed = pairingFailed
    }
}

/// What the owner enters to pair: the computer's code, then the number it shows.
public enum PairingInput {
    public static let numberLength = 8

    /// The pasted or scanned code without the space around it, or nil when there is none.
    public static func code(_ text: String) -> String? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    public static func number(_ text: String) -> String { String(text.filter(\.isNumber).prefix(numberLength)) }

    public static func isComplete(_ number: String) -> Bool { number.count == numberLength }
}

public enum ComputerPairingState: Equatable, Sendable {
    case idle
    case checking
    case confirm(PairingStep)
    case pairing(PairingStep)
    case paired(name: String)
}

/// The paired computers in the owner's order, their feeds and pairing. `client` is the host's own client type,
/// handed back to its views; `mesh` is the same client as the calls made here see it.
@MainActor @Observable
public final class ComputerList<Client> {
    public typealias PairingState = ComputerPairingState

    public let client: Client
    private let mesh: any ComputerClient
    private let store: ReceivedStore
    private let orderKey: String
    private let wording: ComputerListWording

    public private(set) var peers: [Peer] = []
    public private(set) var loaded = false
    public private(set) var peersFailure: String?
    public private(set) var resumeFailure: String?
    public private(set) var feeds: [String: ComputerFeed] = [:]
    public private(set) var order: [String]

    public init(client: Client, mesh: any ComputerClient, store: ReceivedStore, orderKey: String, wording: ComputerListWording) {
        self.client = client
        self.mesh = mesh
        self.store = store
        self.orderKey = orderKey
        self.wording = wording
        self.order = UserDefaults.standard.stringArray(forKey: orderKey) ?? []
    }

    /// Tells the owner about replies from the computers in `ids` until cancelled.
    public func watchReplies(_ ids: [String], notifier: ReplyNotifier) async {
        await notifier.watch(feeds: ids.compactMap { feeds[$0] }, client: mesh)
    }

    public var orderedPeers: [Peer] {
        let rank = Dictionary(order.enumerated().map { (id: $0.element, rank: $0.offset) },
                              uniquingKeysWith: { first, _ in first })
        return peers.enumerated().sorted { a, b in
            let ra = rank[a.element.id] ?? Int.max
            let rb = rank[b.element.id] ?? Int.max
            return ra != rb ? ra < rb : a.offset < b.offset
        }.map(\.element)
    }

    public func move(from source: IndexSet, to destination: Int) {
        var ids = orderedPeers.map(\.id)
        let moved = source.sorted().map { ids[$0] }
        for index in source.sorted(by: >) { ids.remove(at: index) }
        let insertAt = destination - source.filter { $0 < destination }.count
        ids.insert(contentsOf: moved, at: insertAt)
        order = ids
        UserDefaults.standard.set(ids, forKey: orderKey)
    }

    public func reload() async {
        let list = await mesh.peers()
        peersFailure = list.isEmpty ? await mesh.peersFailure() : nil
        resumeFailure = await mesh.resumeFailure()
        for peer in list {
            if let feed = feeds[peer.id] {
                feed.rename(to: peer)
            } else {
                feeds[peer.id] = ComputerFeed(peer: peer, store: store, pickupFailed: wording.pickupFailed)
            }
        }
        let ids = Set(list.map(\.id))
        feeds = feeds.filter { ids.contains($0.key) }
        peers = list
        loaded = true
    }

    public func syncCircle() async {
        let before = Set(peers.map(\.id))
        var changed = false
        for peer in peers { if await mesh.syncCircle(peer: peer) { changed = true } }
        guard changed else { return }
        await reload()
        for id in before.subtracting(peers.map(\.id)) { store.removeAll(peerID: id) }
    }

    public func remove(_ peer: Peer) async {
        await mesh.unpair(peer: peer)
        store.removeAll(peerID: peer.id)
        await reload()
    }

    public private(set) var pairing: PairingState = .idle
    public private(set) var pairingError: String?

    public func beginPairing(code: String) async {
        guard let trimmed = PairingInput.code(code) else { return }
        if case .confirm(let old) = pairing { await mesh.cancelPairing(id: old.id) }
        pairing = .checking
        pairingError = nil
        do {
            let step = try await mesh.beginPairing(qr: trimmed)
            guard case .checking = pairing else {
                // Cancelled while the check ran: the late reply must not revive the pairing.
                if step.joined { await reload() } else { await mesh.cancelPairing(id: step.id) }
                return
            }
            if step.joined {
                pairing = .paired(name: step.hostName)
                await reload()
            } else {
                pairing = .confirm(step)
            }
        } catch {
            guard case .checking = pairing else { return }
            pairing = .idle
            pairingError = error.localizedDescription
        }
    }

    public func completePairing(number: String) async {
        guard case .confirm(let step) = pairing else { return }
        pairing = .pairing(step)
        pairingError = nil
        do {
            let peer = try await mesh.completePairing(id: step.id, code: number.filter(\.isNumber))
            pairing = .paired(name: peer.name)
            await reload()
        } catch {
            pairing = .idle
            pairingError = wording.pairingFailed(error.localizedDescription)
        }
    }

    public func cancelPairing() async {
        let current = pairing
        pairing = .idle
        pairingError = nil
        if case .confirm(let step) = current { await mesh.cancelPairing(id: step.id) }
    }

    public func resetPairing() {
        pairing = .idle
        pairingError = nil
    }

    /// For a pairing view going away: only a finished pairing is cleared, one still under way is kept.
    public func resetCompletedPairing() {
        if case .paired = pairing { resetPairing() }
    }
}

/// What one paired computer last told the phone.
@MainActor @Observable
public final class ComputerFeed {
    public private(set) var peer: Peer
    public var path: ComputerPath = .unknown
    public private(set) var chats: [ChatSummary] = []
    public private(set) var lastLines: [String: String] = [:]
    public private(set) var accountNames: [String] = []
    public private(set) var claudeUsage: [ClaudeAccountUsage] = []
    public private(set) var updatedAt: Date?
    public private(set) var loading = false
    public private(set) var failure: String?
    /// Whether the computer says it can serve a remote desktop session.
    public private(set) var desktopAvailable = false
    /// Whether the computer's owner switched the terminal on for this phone.
    public private(set) var terminalAllowed = false

    private let store: ReceivedStore
    private let pickupFailed: String

    public init(peer: Peer, store: ReceivedStore, pickupFailed: String) {
        self.peer = peer
        self.store = store
        self.pickupFailed = pickupFailed
        path = peer.online ? .online : .unknown
        received = store.entries(peerID: peer.id)
    }

    public private(set) var received: [ReceivedEntry] = []
    public private(set) var receiveFailure: String?
    private var receiving = false

    public func refreshReceived(client: any ComputerClient) async {
        guard !receiving else { return }
        receiving = true
        defer { receiving = false }
        let peer = self.peer
        var firstFailure: String?
        do {
            for item in try await client.receivedItems(peer: peer) {
                do {
                    if !store.has(peerID: peer.id, itemID: item.id) {
                        guard let file = store.destination(peerID: peer.id, item: item) else { continue }
                        do { try await client.takeReceived(peer: peer, item: item, into: file) }
                        catch { store.remove(peerID: peer.id, itemID: item.id); throw error }
                        try store.commit(peerID: peer.id, item: item)
                        received = store.entries(peerID: peer.id)
                    }
                    try await client.acknowledgeReceived(peer: peer, item: item)
                } catch let error as ChatError {
                    firstFailure = firstFailure ?? error.message
                } catch {
                    firstFailure = firstFailure ?? pickupFailed
                }
            }
            receiveFailure = firstFailure
            if !path.isFromMesh { path = .online }
        } catch let error as ChatError {
            receiveFailure = error.message
            if !path.isFromMesh { path = .online }
        } catch {
        }
    }

    public func dismissReceived(_ entry: ReceivedEntry) {
        store.remove(peerID: peer.id, itemID: entry.id)
        received = store.entries(peerID: peer.id)
    }

    public func rename(to peer: Peer) { self.peer = peer }

    public func apply(_ next: ComputerPath) {
        path = next
    }

    public func refreshIfStale(client: any ComputerClient) async {
        if let updatedAt, Date.now.timeIntervalSince(updatedAt) < 20 { return }
        await refresh(client: client)
    }

    public func refresh(client: any ComputerClient) async {
        guard !loading else { return }
        loading = true
        defer { loading = false }
        let peer = self.peer
        do {
            let all = try await client.chats(peer: peer)
            chats = all.sorted { $0.lastActivity > $1.lastActivity }
            updatedAt = .now
            failure = nil
            if !path.isFromMesh { path = .online }
            accountNames = await client.claudeAccounts(peer: peer).values.sorted()
            claudeUsage = await client.claudeUsage(peer: peer)
            let offer = await client.offered(peer: peer)
            desktopAvailable = offer.desktop
            terminalAllowed = offer.terminal
            startLastLines(client: client)
        } catch let error as ChatError {
            failure = error.message
            if error.code != "mesh_unavailable", !path.isFromMesh { path = .online }
        } catch {
            failure = nil
            if !path.isFromMesh { path = .offline }
        }
    }

    private var linesTask: Task<Void, Never>?

    private func startLastLines(client: any ComputerClient) {
        linesTask?.cancel()
        let peer = self.peer
        let ids = chats.prefix(12).map(\.id)
        linesTask = Task { [weak self] in
            for id in ids {
                if Task.isCancelled { return }
                let turns = try? await client.messages(peer: peer, chat: id, limit: 1)
                if let text = turns?.last?.text {
                    let line = Self.firstLine(of: text)
                    if !line.isEmpty { self?.lastLines[id] = line }
                }
            }
        }
    }

    /// The first line that says anything, with its runs of space closed up.
    public nonisolated static func firstLine(of text: String) -> String {
        let line = text.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .first { !$0.isEmpty } ?? ""
        return line.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    public private(set) var admin: AdminQueue?

    public func refreshAdmin(client: any ComputerClient) async {
        do {
            admin = try await client.adminQueue(peer: peer)
        } catch let error as ChatError where error.code == "denied" || error.code == "phone_off" {
            admin = nil
        } catch {}
    }

    public private(set) var spot: SpotTakeover?

    public func refreshSpot(client: any ComputerClient) async {
        do {
            spot = try await client.spotCurrent(peer: peer)
        } catch let error as ChatError where !error.retryable {
            spot = nil
        } catch {}
    }

    /// The requests to offer the owner: something waits and the computer may be reached.
    public var offeredAdmin: AdminQueue? {
        guard path.mayReach, let admin, admin.waitingCount > 0 else { return nil }
        return admin
    }

    /// The takeover to offer the owner, only while the computer may be reached.
    public var offeredSpot: SpotTakeover? { path.mayReach ? spot : nil }

    public private(set) var browserRequests: [BrowserRequest] = []
    public private(set) var browserSessions: [BrowserSession] = []
    /// The sessions that need the owner to sign in.
    public var sessionsWaiting: [BrowserSession] { browserSessions.filter(\.needsOwner) }
    public var browserWaitingCount: Int { browserRequests.count + sessionsWaiting.count }
    public private(set) var browserAvailable = true
    private var browserOffTicks = 0

    public func refreshBrowser(client: any ComputerClient) async {
        if !browserAvailable {
            browserOffTicks += 1
            if browserOffTicks % 15 != 0 { return }
        }
        do {
            browserRequests = try await client.browserPending(peer: peer)
            browserAvailable = true
            browserSessions = (try? await client.browserSessions(peer: peer)) ?? browserSessions
        } catch let error as ChatError
            where ["feature_off", "denied", "phone_off", "unsupported", "unknown_method"].contains(error.code) {
            browserAvailable = false
            browserRequests = []
            browserSessions = []
        } catch {}
    }
}
