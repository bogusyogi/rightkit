#if os(macOS)
import CryptoKit
import RightKitCredentials
import RightKitEngineClient
import RightKitSystem
import XCTest
@testable import RightKitApprovals

/// A host whose engine must never be reached.
private enum Unreached: OwnerApprovalSigning {
    static let setup = OwnerApprovalSetup(
        deviceId: "device", keyFile: { URL(fileURLWithPath: "/nonexistent") }, checkDeviceId: "mac-owner-check",
        checkKeyStorage: .file(URL(fileURLWithPath: "/nonexistent")), checkDevices: [],
        domains: OwnerApprovalDomains(
            approval: "a", recover: "r", device: "d", bind: "b", endorse: "e", grant: "g"),
        recoverReason: { "" }, creationFailed: {},
        call: { _, _ in
            XCTFail("a refused request reached the engine")
            return Data()
        })
}

@MainActor
private final class Desk: HostCommandHandler {
    var applied: [String] = []
    var results: [[String: String]] = []

    func opened(_ envelope: [String: Any]) -> [String: Any]? { envelope["signed"] as? [String: Any] }
    func apply(_ command: [String: Any], verified: Bool) -> [String: String] {
        applied.append(command["command"] as? String ?? "")
        return ["status": "ok"]
    }
    func sign(_ command: [String: Any]) async -> [String: String] { [:] }
    func applyProtected(key: String, value: Any) {}
    func currentValue(of key: String) -> Any? { nil }
    func loosenReason(label: String, from: Any?, to: Any?) -> String { "" }
    func answered(_ command: [String: Any], _ result: [String: String]) { results.append(result) }
    func republish(urgent: Bool) {}
}

final class OwnerRefusalTests: XCTestCase {
    func testABrowserRequestThatIsNotForThisOwnerCheckIsNotSigned() async throws {
        try XCTSkipUnless(SecureEnclave.isAvailable, "every request is refused without a Secure Enclave")
        let good: [String: Any] = [
            "kind": "browser", "request": "br_1", "action": String(repeating: "a", count: 64),
            "nonce": String(repeating: "b", count: 32), "client": "", "device": "mac-owner-check",
        ]
        let bad: [(String, Any)] = [
            ("kind", "approve"), ("request", "br\n1"), ("action", "AA"), ("nonce", "b"),
            ("client", "engine:x"), ("device", "phone"),
        ]
        for (field, value) in bad {
            var sign = good
            sign[field] = value
            do {
                _ = try await Unreached.signBrowser(sign: sign, reason: "")
                XCTFail("signed with \(field) changed")
            } catch {
                XCTAssertEqual(error as? OwnerApprovalFailure, .unavailable)
            }
        }
    }

    func testOnlyTheShownBrowserRequestIsSigned() {
        let shown = BrowserSignInFlow.Request(
            id: "br_1", device: .init(id: "local", name: "Desk"), sites: ["a.example", "b.example"], chat: "c",
            reason: "why", computer: "Desk", minutes: 30)
        func sign(_ text: String) -> [String: Any] {
            let action = SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
            return ["request": "br_1", "nonce": "n", "action": action]
        }
        let paired = sign("pulse.browser.v1\nbr_1\na.example,b.example\nc\nn")
        let here = sign("pulse.browser.v2\nbr_1\na.example,b.example\nc\nwhy\nDesk\n30\n0\nn")
        XCTAssertTrue(BrowserSignInFlow.signs(paired, shown, nonce: "n"))
        XCTAssertTrue(BrowserSignInFlow.signs(here, shown, nonce: "n"))
        XCTAssertFalse(BrowserSignInFlow.signs(paired, shown, nonce: "m"))
        XCTAssertFalse(BrowserSignInFlow.signs(sign("pulse.browser.v1\nbr_1\nevil.example\nc\nn"), shown, nonce: "n"))
        XCTAssertFalse(BrowserSignInFlow.signs(
            sign("pulse.browser.v2\nbr_1\na.example,b.example\nc\nwhy\nDesk\n30\n1\nn"), shown, nonce: "n"))
    }

    func testOneIdOnTwoComputersIsTwoCards() {
        func card(_ device: String) -> BrowserSignInFlow.Card {
            .request(.init(id: "br_1", device: .init(id: device, name: device), sites: ["a.example"],
                           chat: "", reason: ""))
        }
        XCTAssertEqual(card("one"), card("one"))
        XCTAssertNotEqual(card("one"), card("two"))
    }

    @MainActor
    func testTheCommandDeskRefusesUnsignedCommandsAndASignatureDoesNotWidenSet() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        try Data(#"{"command":"quit"}"#.utf8).write(to: folder.appendingPathComponent("1.json"))
        try Data(#"{"signed":{"command":"set","key":"unlisted","value":1}}"#.utf8)
            .write(to: folder.appendingPathComponent("2.json"))
        let handler = Desk()
        let desk = HostCommandDesk(
            queue: RightKitCommandFileQueue(directory: folder),
            engine: HostEngineLink(healthy: { false }, note: { _ in }, makeEngine: { fatalError() }),
            signCommand: "sign", commandPrefix: "cmd.",
            rules: HostCommandRules(
                ownerCommands: ["quit"], ownerTargets: [:], protectedKeys: [], protectedPrefixes: [],
                userSettable: ["plain"], userSettablePrefixes: []),
            handler: handler)
        desk.drain()
        func reason(_ name: String) throws -> String? {
            let data = try Data(contentsOf: folder.appendingPathComponent("results/\(name).json"))
            return (try JSONSerialization.jsonObject(with: data) as? [String: String])?["reason"]
        }
        XCTAssertEqual(try reason("1"), "owner_channel_required")
        XCTAssertEqual(try reason("2"), "protected_setting")
        XCTAssertEqual(handler.applied, [])
    }
}
#endif
