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
                         age: TimeInterval = 0, heldSend: TimeInterval = 1,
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
                                          afterHover: 1, heldSend: heldSend, receipt: 1),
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

    func testAHeldSendThatWaitedTooLongIsSaidNotToHaveGone() async throws {
        let session = try await open([desk], running: false, heldSend: 0)
        let host = PasteHost()
        session.host = host
        session.send(urls: [], text: "late")
        let running = #"{"running":true,"devices":[],"incoming":[],"transfers":[],"updatedAt":0}"#
        session.apply(try JSONDecoder().decode(RightKitShareState.self, from: Data(running.utf8)))
        XCTAssertEqual(host.stopped, 1)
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

/// A host that names a mailbox and shows nothing.
private final class PasteHost: RightKitShareSessionHost {
    var shareMailboxID = ""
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
    var stopped = 0
    func noteSharingStopped(_ error: String?) { stopped += 1 }
    func noteSendNotice(_ text: String) {}
    func shareSent(to peer: RightKitShareDevice, detail: String?) {}
    func announce(_ outcome: RightKitShareOutcome, of transfer: RightKitShareTransfer, saveFolder: String?) {}
    func showReceivedFiles(_ paths: [String]) {}
    func copyReceivedText(_ text: String) {}
    func openReceivedLink(_ text: String) {}
}
#endif
