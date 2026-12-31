import XCTest
@testable import RightKitMeshClient

/// Holds a pairing check until the test releases it.
actor PairingGate {
    private var open = false
    private var waiter: CheckedContinuation<Void, Never>?

    func wait() async {
        if open { return }
        await withCheckedContinuation { waiter = $0 }
    }

    func release() {
        open = true
        waiter?.resume()
        waiter = nil
    }
}

/// A computer client that keeps what it was asked, in order.
actor RecordingComputerClient: ComputerClient {
    private(set) var calls: [String] = []
    private let paired: [Peer]
    private let queue: AdminQueue?
    private let takeover: SpotTakeover?
    private let step: PairingStep?
    private let pairingGate: PairingGate?

    init(
        paired: [Peer] = [], queue: AdminQueue? = nil, takeover: SpotTakeover? = nil, step: PairingStep? = nil,
        pairingGate: PairingGate? = nil
    ) {
        self.paired = paired
        self.queue = queue
        self.takeover = takeover
        self.step = step
        self.pairingGate = pairingGate
    }

    func peers() async -> [Peer] { calls.append("peers"); return paired }
    func peersFailure() async -> String? { nil }
    func resumeFailure() async -> String? { nil }
    func syncCircle(peer: Peer) async -> Bool { calls.append("sync"); return false }
    func chats(peer: Peer) async throws -> [ChatSummary] { calls.append("chats"); return [] }
    func claudeAccounts(peer: Peer) async -> [String: String] { [:] }
    func claudeUsage(peer: Peer) async -> [ClaudeAccountUsage] { [] }
    func messages(peer: Peer, chat: String, limit: Int) async throws -> [ChatMessage] { [] }
    func receivedItems(peer: Peer) async throws -> [ReceivedItem] { calls.append("received"); return [] }

    func beginPairing(qr: String) async throws -> PairingStep {
        if let pairingGate { await pairingGate.wait() }
        guard let step else { throw CancellationError() }
        return step
    }
    func completePairing(id: String, code: String) async throws -> Peer { throw CancellationError() }
    func cancelPairing(id: String) async { calls.append("cancel") }
    func unpair(peer: Peer) async {}
    func takeReceived(peer: Peer, item: ReceivedItem, into file: URL) async throws { throw CancellationError() }
    func acknowledgeReceived(peer: Peer, item: ReceivedItem) async throws { throw CancellationError() }
    func adminQueue(peer: Peer) async throws -> AdminQueue {
        guard let queue else { throw CancellationError() }
        return queue
    }
    func spotCurrent(peer: Peer) async throws -> SpotTakeover? { takeover }
    func renewActivityLease(peer: Peer) async {}
    func offered(peer: Peer) async -> ComputerOffer {
        calls.append("offered")
        return ComputerOffer(desktop: true, terminal: true)
    }
    func browserPending(peer: Peer) async throws -> [BrowserRequest] { [] }
    func browserSessions(peer: Peer) async throws -> [BrowserSession] { [] }
    func browserChallenge(peer: Peer, id: String) async throws -> String { throw CancellationError() }
    func browserApprove(peer: Peer, id: String, nonce: String, keyID: String, sig: String) async throws -> String { throw CancellationError() }
    func browserDeny(peer: Peer, id: String) async throws {}
    func browserFrame(peer: Peer, session: String, afterSeq: Int) async throws -> BrowserFrame { throw CancellationError() }
    func browserInput(peer: Peer, session: String, events: [BrowserInputEvent]) async throws {}
    func browserDone(peer: Peer, session: String) async throws {}
}

@MainActor
final class ComputerUpkeepTests: XCTestCase {
    private let peer = Peer(id: "p", name: "Desk", platform: .mac, online: true)
    private var store: ReceivedStore {
        ReceivedStore(location: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString))
    }

    func testALockedPhoneDoesNotPickUpWhatWasSent() async {
        let client = RecordingComputerClient()
        let feed = ComputerFeed(peer: peer, store: store, pickupFailed: "failed")
        await feed.pickUpReceived(client: client, locked: { true })
        let locked = await client.calls
        XCTAssertEqual(locked, [])
        await feed.pickUpReceived(client: client, locked: { false })
        let unlocked = await client.calls
        XCTAssertEqual(unlocked, ["received"])
    }

    func testAnOfflineComputerOffersNoTakeoverOrRequests() async {
        let queue = AdminQueue(needsPassword: false, requests: [AdminRequest(
            id: "r", machine: "Desk", command: "ls", folder: nil, reason: "why", agent: "a",
            commandHash: "h", expires: .distantFuture, triesLeft: 3, lastError: nil)])
        let takeover = SpotTakeover(id: "s", label: "Sign in", app: "Browser")
        let client = RecordingComputerClient(queue: queue, takeover: takeover)
        let feed = ComputerFeed(peer: peer, store: store, pickupFailed: "failed")
        await feed.refreshAdmin(client: client)
        await feed.refreshSpot(client: client)
        for path in [ComputerPath.unknown, .online, .nearby, .direct, .relayed] {
            feed.apply(path)
            XCTAssertEqual(feed.offeredAdmin, queue)
            XCTAssertEqual(feed.offeredSpot, takeover)
        }
        feed.apply(.offline)
        XCTAssertNil(feed.offeredAdmin)
        XCTAssertNil(feed.offeredSpot)
    }

    func testAnEmptyQueueIsNotOffered() async {
        let client = RecordingComputerClient(queue: AdminQueue(needsPassword: true, requests: []))
        let feed = ComputerFeed(peer: peer, store: store, pickupFailed: "failed")
        await feed.refreshAdmin(client: client)
        XCTAssertNil(feed.offeredAdmin)
    }

    func testPullingReadsTheChatsThenTheOfferThenWhatWasSent() async {
        let client = RecordingComputerClient()
        let feed = ComputerFeed(peer: peer, store: store, pickupFailed: "failed")
        await feed.pullToRefresh(client: client, locked: { false })
        let calls = await client.calls
        XCTAssertEqual(calls, ["chats", "offered", "received"])
    }
}

@MainActor
final class ComputerStartTests: XCTestCase {
    private func list(_ client: RecordingComputerClient) -> ComputerList<RecordingComputerClient> {
        ComputerList(
            client: client, mesh: client,
            store: ReceivedStore(location: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)),
            orderKey: "test.order.\(UUID().uuidString)",
            wording: ComputerListWording(pickupFailed: "", pairingFailed: { $0 }))
    }

    func testAPairedComputerCountsAsSetUpAfterTheListAndCircleAreRead() async {
        let client = RecordingComputerClient(paired: [Peer(id: "p", name: "Desk", platform: .mac, online: true)])
        var setUp = 0
        await list(client).start { setUp += 1 }
        let calls = await client.calls
        XCTAssertEqual(calls, ["peers", "sync"])
        XCTAssertEqual(setUp, 1)
    }

    func testAViewGoingAwayClearsOnlyAFinishedPairing() async {
        let waiting = PairingStep(id: "s", hostName: "Desk", fingerprint: "f")
        let pending = list(RecordingComputerClient(step: waiting))
        await pending.beginPairing(code: "code")
        pending.resetCompletedPairing()
        XCTAssertEqual(pending.pairing, .confirm(waiting))

        let joined = list(RecordingComputerClient(step: PairingStep(id: "s", hostName: "Desk", fingerprint: "f", joined: true)))
        await joined.beginPairing(code: "code")
        XCTAssertEqual(joined.pairing, .paired(name: "Desk"))
        joined.resetCompletedPairing()
        XCTAssertEqual(joined.pairing, .idle)
    }

    @MainActor
    func testACancelDuringTheCheckIsNotRevivedByTheLateReply() async {
        let gate = PairingGate()
        let client = RecordingComputerClient(
            step: PairingStep(id: "s", hostName: "Desk", fingerprint: "f"), pairingGate: gate)
        let computers = ComputerList(
            client: client, mesh: client,
            store: ReceivedStore(location: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)),
            orderKey: "test.order.\(UUID().uuidString)",
            wording: ComputerListWording(pickupFailed: "", pairingFailed: { $0 }))
        let begin = Task { await computers.beginPairing(code: "code") }
        while computers.pairing != .checking { await Task.yield() }
        await computers.cancelPairing()
        await gate.release()
        await begin.value
        XCTAssertEqual(computers.pairing, .idle)
        let calls = await client.calls
        XCTAssertEqual(calls, ["cancel"], "the pairing the reply carried is cancelled on the mesh")
    }

    func testNoComputerLeavesSetupOpen() async {
        var setUp = 0
        await list(RecordingComputerClient()).start { setUp += 1 }
        XCTAssertEqual(setUp, 0)
    }
}
