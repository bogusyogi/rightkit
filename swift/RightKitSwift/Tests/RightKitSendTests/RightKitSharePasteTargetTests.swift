#if os(macOS)
import AppKit
import XCTest
@testable import RightKitSend

/// Where a paste from the pasteboard goes, which presses send and when the paste chord is taken.
@MainActor
final class RightKitSharePasteTargetTests: XCTestCase {
    private let desk = #"{"fingerprint":"desk","alias":"desk","deviceModel":"macOS","protocol":"mesh","path":"direct"}"#
    private let away = #"{"fingerprint":"away","alias":"away","deviceModel":"Windows","protocol":"mesh"}"#
    private let phone = #"{"fingerprint":"phone","alias":"phone"}"#
    private let denied = #"{"fingerprint":"denied","alias":"denied","state":"deny"}"#

    private func open(_ devices: [String], running: Bool = true,
                         age: TimeInterval = 0,
                         pasteboard: NSPasteboard = NSPasteboard(name: .init("share-paste-tests"))) async throws -> RightKitShareSession<PasteHost> {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        let stateURL = folder.appendingPathComponent("state.json")
        let updatedAt = (Date().timeIntervalSince1970 - age) * 1000
        let json = #"{"running":\#(running),"devices":[\#(devices.joined(separator: ","))],"incoming":[],"transfers":[],"updatedAt":\#(updatedAt)}"#
        try Data(json.utf8).write(to: stateURL)
        let bridge = RightKitShareBridge(stateURL: stateURL, commandsDirectory: folder.appendingPathComponent("cmd"),
                                         queueLabel: "share-paste-tests", staleAfter: 60, relaunchAfter: 60,
                                         commandPosted: {})
        let read = expectation(description: "state read")
        bridge.onState = { _ in read.fulfill() }
        bridge.read()
        await fulfillment(of: [read], timeout: 5)
        return RightKitShareSession<PasteHost>(
            bridge: bridge,
            history: RightKitShareHistory(lastURL: folder.appendingPathComponent("last.json"),
                                          shelfURL: folder.appendingPathComponent("shelf.json"),
                                          textCap: 16, tileCap: 8, truncatedMark: "~"),
            timings: RightKitShareTimings(choose: 1, sendStart: 1, sendProblem: 1, noteProblem: 1, note: 1,
                                          afterHover: 1, heldSend: 1, receipt: 1),
            pasteboard: pasteboard)
    }

    func testAPasteGoesToTheChosenDeviceElseToTheDefault() async throws {
        let session = try await open([phone, desk])
        let phoneDevice = try XCTUnwrap(session.devices.first { $0.fingerprint == "phone" })
        let deskDevice = try XCTUnwrap(session.devices.first { $0.fingerprint == "desk" })

        let byDefault = try XCTUnwrap(session.pasteTarget(nil))
        XCTAssertEqual(byDefault.device.fingerprint, "desk")
        XCTAssertTrue(byDefault.isDefault)

        let other = try XCTUnwrap(session.pasteTarget(phoneDevice))
        XCTAssertEqual(other.device.fingerprint, "phone")
        XCTAssertFalse(other.isDefault)

        XCTAssertEqual(session.pasteTarget(deskDevice)?.isDefault, true)
    }

    func testWithoutADefaultOnlyAChosenDeviceTakesAPaste() async throws {
        let session = try await open([phone])
        XCTAssertNil(session.pasteTarget(nil))
        XCTAssertEqual(session.pasteTarget(session.devices.first)?.isDefault, false)
    }

    func testAPressSendsOnlyToAReachableKnownBox() async throws {
        let session = try await open([desk, away, denied])
        XCTAssertEqual(session.reachableBox("desk")?.id, "desk")
        XCTAssertNil(session.reachableBox("away"), "offline with no mailbox")
        XCTAssertNil(session.reachableBox("denied"))
        XCTAssertNil(session.reachableBox("nobody"))
    }

    func testAnOfflineComputerIsReachableWhileTextCanWaitInItsMailbox() async throws {
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        pasteboard.clearContents()
        pasteboard.setString("queued", forType: .string)
        let session = try await open([away], pasteboard: pasteboard)
        let host = PasteHost()
        host.shareMailboxID = "box"
        session.host = host
        XCTAssertEqual(session.reachableBox("away")?.queues, true)
        withExtendedLifetime(host) {}
    }

    func testThePasteChordIsTakenOnlyOverATargetWhileSharingRuns() async throws {
        let up = try await open([desk])
        XCTAssertTrue(up.capturesPaste(hovered: true))
        XCTAssertFalse(up.capturesPaste(hovered: false))
        let stopped = try await open([desk], running: false)
        XCTAssertFalse(stopped.capturesPaste(hovered: true))
        let quiet = try await open([desk], age: 3600)
        XCTAssertFalse(quiet.capturesPaste(hovered: true))
    }
}

/// Which transfer a send card follows and where a send that waited for sharing goes.
@MainActor
final class RightKitShareRequestTests: XCTestCase {
    private let desk = #"{"fingerprint":"desk","alias":"desk","deviceModel":"macOS","protocol":"mesh","path":"direct"}"#
    private let phone = #"{"fingerprint":"phone","alias":"phone"}"#
    private var folder = URL(fileURLWithPath: NSTemporaryDirectory())

    private func json(_ devices: [String], running: Bool = true, transfers: [String] = [],
                      requests: String = "{}") -> String {
        let now = Date().timeIntervalSince1970 * 1000
        return #"{"running":\#(running),"devices":[\#(devices.joined(separator: ","))],"incoming":[],"transfers":[\#(transfers.joined(separator: ","))],"sendRequests":\#(requests),"updatedAt":\#(now)}"#
    }

    private func row(_ id: String, _ state: String) -> String {
        #"{"id":"\#(id)","direction":"send","peer":"p","state":"\#(state)","totalBytes":4,"doneBytes":4,"filesTotal":1,"filesDone":1}"#
    }

    private func read(_ bridge: RightKitShareBridge, _ text: String) async throws -> RightKitShareState {
        try Data(text.utf8).write(to: folder.appendingPathComponent("state.json"))
        let done = expectation(description: "state read")
        var state: RightKitShareState?
        bridge.onState = { state = $0; done.fulfill() }
        bridge.read()
        await fulfillment(of: [done], timeout: 5)
        bridge.onState = nil
        return try XCTUnwrap(state)
    }

    private func open(_ host: PasteHost) throws -> (RightKitShareSession<PasteHost>, RightKitShareBridge) {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let made = folder
        addTeardownBlock { try? FileManager.default.removeItem(at: made) }
        let bridge = RightKitShareBridge(stateURL: folder.appendingPathComponent("state.json"),
                                         commandsDirectory: folder.appendingPathComponent("cmd"),
                                         queueLabel: "share-request-tests", staleAfter: 60, relaunchAfter: 60,
                                         commandPosted: {})
        let session = RightKitShareSession<PasteHost>(
            bridge: bridge,
            history: RightKitShareHistory(lastURL: folder.appendingPathComponent("last.json"),
                                          shelfURL: folder.appendingPathComponent("shelf.json"),
                                          textCap: 16, tileCap: 8, truncatedMark: "~"),
            timings: RightKitShareTimings(choose: 30, sendStart: 30, sendProblem: 30, noteProblem: 30, note: 30,
                                          afterHover: 30, heldSend: 30, receipt: 30))
        session.host = host
        return (session, bridge)
    }

    private func sends() async throws -> [[String: Any]] {
        try await Task.sleep(nanoseconds: 300_000_000)
        let commands = folder.appendingPathComponent("cmd")
        let names = (try? FileManager.default.contentsOfDirectory(atPath: commands.path)) ?? []
        return names.sorted().compactMap { name in
            (try? Data(contentsOf: commands.appendingPathComponent(name)))
                .flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
        }.filter { $0["command"] as? String == "send" }
    }

    func testASendFollowsOnlyItsOwnRequest() async throws {
        let host = PasteHost()
        let (session, bridge) = try open(host)
        session.apply(try await read(bridge, json([desk, phone])))
        session.send(urls: [], text: "hello", to: session.devices.first { $0.fingerprint == "desk" })
        let posted = try await sends()
        let request = try XCTUnwrap(posted.first?["requestId"] as? String)

        session.apply(try await read(bridge, json([desk, phone], transfers: [row("other", "done")])))
        XCTAssertEqual(host.sent, [])
        XCTAssertEqual(session.card, .sending)

        session.apply(try await read(bridge, json(
            [desk, phone], transfers: [row("other", "done"), row("mine", "done")],
            requests: #"{"\#(request)":"mine"}"#)))
        XCTAssertEqual(host.sent, ["desk"])
    }

    func testAHeldSendWaitsForItsChosenDevice() async throws {
        let host = PasteHost()
        let (session, bridge) = try open(host)
        _ = try await read(bridge, json([desk]))
        let chosen = try XCTUnwrap(session.devices.first)
        _ = try await read(bridge, json([], running: false))
        session.send(urls: [], text: "hello", to: chosen)

        session.apply(try await read(bridge, json([phone])))
        let early = try await sends()
        XCTAssertTrue(early.isEmpty)

        session.apply(try await read(bridge, json([phone, desk])))
        let targets = try await sends().compactMap { $0["to"] as? String }
        XCTAssertEqual(targets, ["desk"])
    }
}

/// A host that names a mailbox and shows nothing.
private final class PasteHost: RightKitShareSessionHost {
    var shareMailboxID = ""
    var sent: [String] = []
    var shareExpiryHeld: Bool { false }
    var shareShelfOn: Bool { false }
    var shareDefaultDeviceID: String { "" }

    func showShareCard(_ prompt: String) {}
    func updateShareCard(_ prompt: String?) {}
    func shareDelivered() {}
    func incomingPrompt(_ request: RightKitShareIncoming, saveFolder: String?) -> String { "" }
    func choosePrompt() -> String { "" }
    func sendingPrompt(_ transfer: RightKitShareTransfer?, peer: RightKitShareDevice, summary: String) -> String { "" }
    func notePrompt(title: String, detail: String, problem: Bool, actionLabel: String?) -> String { "" }
    func sendSummary(urls: [URL], text: String?) -> String { "" }
    func noteSharingStarting() {}
    func noteSharingStopped(_ error: String?) {}
    func noteSendNotice(_ text: String) {}
    func shareSent(to peer: RightKitShareDevice, detail: String?) { sent.append(peer.fingerprint) }
    func announce(_ outcome: RightKitShareOutcome, of transfer: RightKitShareTransfer, saveFolder: String?) {}
    func showReceivedFiles(_ paths: [String]) {}
    func copyReceivedText(_ text: String) {}
    func openReceivedLink(_ text: String) {}
}
#endif
