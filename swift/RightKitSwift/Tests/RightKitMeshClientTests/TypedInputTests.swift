import XCTest
@testable import RightKitMeshClient

private actor SpotStub: SpotClient {
    private(set) var sent: [SpotEvent] = []
    func spotFrame(peer: Peer, id: String) async throws -> Data { Data() }
    func spotInput(peer: Peer, id: String, events: [SpotEvent]) async throws { sent += events }
    func spotEnd(peer: Peer, id: String, done: Bool) async throws {}
}

private struct ThreadStub: ChatThreadClient {
    func chats(peer: Peer) async throws -> [ChatSummary] { [] }
    func page(peer: Peer, chat: String, limit: Int, sinceMs: UInt64?) async throws -> ChatPage { ChatPage(turns: []) }
    func send(peer: Peer, chat: String, text: String) async throws -> SendReceipt { throw CancellationError() }
}

@MainActor
final class TypedInputTests: XCTestCase {
    private let peer = Peer(id: "p", name: "Desk", platform: .mac, online: true)

    private func session(_ client: SpotStub) -> SpotSession<Data> {
        SpotSession(
            client: client, computer: peer, computerName: "Desk", id: "s",
            wording: SpotWording(couldNotReach: { $0 }, endNotReached: { $0 }), decode: { $0 })
    }

    func testTypedTextIsDroppedWhenInactive() {
        let spot = session(SpotStub())
        spot.text = "secret"
        spot.sceneChanged(active: true)
        XCTAssertEqual(spot.text, "secret")
        spot.sceneChanged(active: false)
        XCTAssertEqual(spot.text, "")
    }

    func testSendClearsTextAndTapsStayInThePicture() async {
        let client = SpotStub()
        let spot = session(client)
        spot.text = "secret"
        spot.sendText()
        XCTAssertEqual(spot.text, "")
        spot.tap(at: CGPoint(x: -5, y: 300), in: CGSize(width: 100, height: 200))
        _ = await spot.finish(done: true, ended: {})
        let sent = await client.sent
        guard sent.count == 2, case .text(let text) = sent[0], case .tap(let x, let y) = sent[1] else {
            return XCTFail("\(sent)")
        }
        XCTAssertEqual(text, "secret")
        XCTAssertEqual(x, 0)
        XCTAssertEqual(y, 1)
    }

    func testTheTakeoverOpensOnlyAfterTheOwnerPasses() async {
        var opened = 0
        await SpotSession<Data>.open(reason: "r", confirmOwner: { _ in false }, opened: { opened += 1 })
        XCTAssertEqual(opened, 0)
        await SpotSession<Data>.open(reason: "r", confirmOwner: { _ in true }, opened: { opened += 1 })
        XCTAssertEqual(opened, 1)
    }

    func testEmptyTextIsNotTyped() async {
        let client = SpotStub()
        let spot = session(client)
        XCTAssertFalse(spot.canSendText)
        spot.sendText()
        _ = await spot.finish(done: true, ended: {})
        let sent = await client.sent
        XCTAssertTrue(sent.isEmpty)
    }

    func testAChatSendsOnlyWithTextAndAReachableComputer() async {
        let chat = ChatSummary(
            id: "codex:1", peer: peer, title: "t", harness: .codex, lastActivity: .now, busy: false, account: nil)
        let store = ReceivedStore(location: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString))
        let feed = ComputerFeed(peer: peer, store: store, pickupFailed: "")
        let thread = ChatThread(
            client: ThreadStub(), chat: chat, feed: feed,
            wording: ChatThreadWording(unreadable: "", couldNotReach: { $0 }),
            tracking: ChatReplyTracking(newestReplyKey: { _ in nil }, markSeen: { _ in }, recordSend: { _, _, _ in }))
        XCTAssertFalse(thread.isEmpty)
        thread.draft = " \n"
        XCTAssertFalse(thread.canSend)
        thread.draft = "hello"
        XCTAssertTrue(thread.canSend)
        feed.path = .offline
        XCTAssertFalse(thread.canSend)
        await thread.send()
        XCTAssertEqual(thread.draft, "hello")
        XCTAssertTrue(thread.outgoing.isEmpty)
        await thread.load()
        XCTAssertTrue(thread.isEmpty)
    }

    func testShowAllIsOfferedOnlyWithoutASearch() {
        let old = ChatSummary(
            id: "codex:1", peer: peer, title: "t", harness: .codex, lastActivity: .distantPast, busy: false, account: nil)
        func offers(_ chats: [ChatSummary], query: String = "", showAll: Bool = false) -> Bool {
            ChatListing(
                chats: chats, query: query, showAll: showAll, filter: nil, filtering: false, harnessLabel: { _ in "" }
            ).offersShowAll
        }
        XCTAssertTrue(offers([old]))
        XCTAssertTrue(offers([], showAll: true))
        XCTAssertFalse(offers([]))
        XCTAssertFalse(offers([old], query: "x", showAll: true))
    }

    func testWatchAsksTheIntervalBeforeEachWaitAndStopsWhenCancelled() async {
        let chat = ChatSummary(
            id: "codex:1", peer: peer, title: "t", harness: .codex, lastActivity: .now, busy: false, account: nil)
        let store = ReceivedStore(location: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString))
        let thread = ChatThread(
            client: ThreadStub(), chat: chat, feed: ComputerFeed(peer: peer, store: store, pickupFailed: ""),
            wording: ChatThreadWording(unreadable: "", couldNotReach: { $0 }),
            tracking: ChatReplyTracking(newestReplyKey: { _ in nil }, markSeen: { _ in }, recordSend: { _, _, _ in }))
        let asked = await Task {
            var asked = 0
            await thread.watch {
                asked += 1
                if asked == 3 { withUnsafeCurrentTask { $0?.cancel() } }
                return .zero
            }
            return asked
        }.value
        XCTAssertEqual(asked, 3)
    }
}
