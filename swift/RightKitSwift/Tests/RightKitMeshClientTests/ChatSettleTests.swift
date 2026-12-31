import XCTest
@testable import RightKitMeshClient

/// A chat whose turns the test sets, and whose sends are delivered at once.
private actor ScriptedChatClient: ChatThreadClient {
    private var turns: [ChatMessage]

    init(turns: [ChatMessage]) { self.turns = turns }

    func setTurns(_ next: [ChatMessage]) { turns = next }
    func chats(peer: Peer) async throws -> [ChatSummary] { [] }
    func page(peer: Peer, chat: String, limit: Int, sinceMs: UInt64?) async throws -> ChatPage { ChatPage(turns: turns) }
    func send(peer: Peer, chat: String, text: String) async throws -> SendReceipt { .delivered }
}

@MainActor
final class ChatSettleTests: XCTestCase {
    private let peer = Peer(id: "p", name: "Desk", platform: .mac, online: true)

    func testAnIdenticalEarlierTurnDoesNotSettleANewSend() async {
        let earlier = ChatMessage(id: "t1", fromMe: true, text: "continue", date: .distantPast)
        let client = ScriptedChatClient(turns: [earlier])
        let chat = ChatSummary(
            id: "codex:1", peer: peer, title: "t", harness: .codex, lastActivity: .now, busy: false, account: nil)
        let feed = ComputerFeed(
            peer: peer,
            store: ReceivedStore(location: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)),
            pickupFailed: "")
        let thread = ChatThread(
            client: client, chat: chat, feed: feed,
            wording: ChatThreadWording(unreadable: "", couldNotReach: { $0 }),
            tracking: ChatReplyTracking(newestReplyKey: { _ in nil }, markSeen: { _ in }, recordSend: { _, _, _ in }))
        await thread.load()

        thread.draft = "continue"
        await thread.send()
        // The new turn is not in the chat yet: the send stays outstanding instead of settling on the old turn.
        await thread.load()
        XCTAssertEqual(thread.outgoing.count, 1)
        XCTAssertNil(thread.receipt(for: earlier))

        let arrived = ChatMessage(id: "t2", fromMe: true, text: "continue", date: .now)
        await client.setTurns([earlier, arrived])
        await thread.load()
        XCTAssertTrue(thread.outgoing.isEmpty)
        XCTAssertEqual(thread.receipt(for: arrived), SendReceipt.delivered)
        XCTAssertNil(thread.receipt(for: earlier))
    }

    func testAWhitespaceOnlySearchIsNoSearchForShowAll() {
        let old = ChatSummary(
            id: "codex:1", peer: peer, title: "t", harness: .codex, lastActivity: .distantPast, busy: false, account: nil)
        let listing = ChatListing(
            chats: [old], query: " ", showAll: false, filter: nil, filtering: false, harnessLabel: { _ in "" })
        XCTAssertTrue(listing.visible.isEmpty, "the recent filter hides the old chat")
        XCTAssertTrue(listing.offersShowAll, "so the Show all switch must be offered")
    }
}
