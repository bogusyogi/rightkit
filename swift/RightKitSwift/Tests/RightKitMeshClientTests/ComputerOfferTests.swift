import XCTest
@testable import RightKitMeshClient

@MainActor
final class ComputerOfferTests: XCTestCase {
    func testOneHelloAnswersDesktopAndTerminal() async {
        let both = ComputerOffer(hello: Data(#"{"methods":["desktop.start"],"terminal":{"allowed":true}}"#.utf8))
        XCTAssertEqual(both, ComputerOffer(desktop: true, terminal: true))
        XCTAssertEqual(ComputerOffer(hello: Data(#"{"methods":["phone.hello"]}"#.utf8)), ComputerOffer())

        let client = RecordingComputerClient()
        let feed = ComputerFeed(
            peer: Peer(id: "p", name: "Desk", platform: .mac, online: true),
            store: ReceivedStore(location: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)),
            pickupFailed: "")
        await feed.refresh(client: client)
        let offers = await client.calls.filter { $0 == "offered" }
        XCTAssertEqual(offers.count, 1)
        XCTAssertTrue(feed.desktopAvailable)
        XCTAssertTrue(feed.terminalAllowed)
    }
}
