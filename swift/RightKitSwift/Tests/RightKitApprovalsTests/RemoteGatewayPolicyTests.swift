import RightKitCredentials
import XCTest

@testable import RightKitApprovals

#if os(macOS)
private enum TestSigner: OwnerApprovalSigning {
    static let setup = OwnerApprovalSetup(
        deviceId: "device", keyFile: { URL(fileURLWithPath: "/nonexistent/owner.key") }, checkDeviceId: "check",
        checkKeyStorage: .file(URL(fileURLWithPath: "/nonexistent/check.key")), checkDevices: [],
        domains: OwnerApprovalDomains(
            approval: "test.approval", recover: "test.recover", device: "test.device", bind: "test.bind",
            endorse: "test.endorse", grant: "test.grant"),
        recoverReason: { "recover" }, creationFailed: {}, call: { _, _ in Data() })
}
#endif

final class RemoteGatewayPolicyTests: XCTestCase {
    private static let gateway = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("crates/rightkit-remote-gateway-tools/src")

    private func matches(_ pattern: String, in text: String) throws -> [[String]] {
        let regex = try NSRegularExpression(pattern: pattern)
        return regex.matches(in: text, range: NSRange(text.startIndex..., in: text)).map { match in
            (1..<match.numberOfRanges).map { index in
                Range(match.range(at: index), in: text).map { String(text[$0]) } ?? ""
            }
        }
    }

    /// The names in the gateway's `pub const <name>: &[&str]`, with its `KEY_` constants resolved.
    private func gatewayList(_ name: String, in file: String) throws -> [String] {
        let text = try String(contentsOf: Self.gateway.appendingPathComponent(file), encoding: .utf8)
        let start = try XCTUnwrap(text.range(of: "pub const \(name): &[&str] = &["))
        let end = try XCTUnwrap(text.range(of: "];", range: start.upperBound..<text.endIndex))
        let constants = Dictionary(
            try matches(#"pub const (KEY_\w+): &str\s*=\s*"([^"]*)""#, in: text).map { ($0[0], $0[1]) },
            uniquingKeysWith: { first, _ in first })
        return try matches(#"\b(KEY_\w+)\b|"([^"]*)""#, in: String(text[start.upperBound..<end.lowerBound]))
            .map { (match: [String]) -> String in
                if match[0].isEmpty { return match[1] }
                return try XCTUnwrap(constants[match[0]])
            }
    }

    func testTheListsAreTheGatewaysLists() throws {
        XCTAssertEqual(
            RemoteGatewayPolicy.protectedKeys, Set(try gatewayList("PROTECTED_KEYS", in: "settings.rs")))
        XCTAssertEqual(
            RemoteGatewayPolicy.protectedPrefixes, try gatewayList("PROTECTED_PREFIXES", in: "settings.rs"))
        XCTAssertEqual(
            RemoteGatewayPolicy.ownerCommands, Set(try gatewayList("OWNER_COMMANDS", in: "owner_settings.rs")))
    }

    func testSigningReasonsFollowTheOperation() {
        let reasons = OwnerSigningReasons(bind: "b", device: "d", savePushKey: "s", removePushKey: "r")
        XCTAssertEqual(reasons.reason(op: "push.key:ab12"), "s")
        XCTAssertEqual(reasons.reason(op: "push.key.clear"), "r")
        XCTAssertEqual(reasons.reason(op: "join"), "d")
    }

    func testPromptValues() {
        func text(_ value: Any?) -> String { OwnerPromptValue.text(value, on: "on", off: "off", unknown: "?") }
        XCTAssertEqual(text(["a", "b"]), "\u{201C}a, b\u{201D}")
        XCTAssertEqual(text("a"), "\u{201C}a\u{201D}")
        XCTAssertEqual(text(true), "on")
        XCTAssertEqual(text(false), "off")
        XCTAssertEqual(text(nil), "?")
    }

    #if os(macOS)
    func testOnlyListedTargetsAndKeysAreTheOwners() {
        let rules = HostCommandRules.remoteGateway(userSettable: ["plain"], userSettablePrefixes: ["free."])
        XCTAssertTrue(rules.needsOwner(["command": "permissionRequest", "id": "helper"]))
        XCTAssertFalse(rules.needsOwner(["command": "permissionRequest", "id": "camera"]))
        XCTAssertTrue(rules.isProtected("chatUnlock"))
        XCTAssertTrue(rules.isProtected("remoteScreenLater"))
        XCTAssertNil(rules.refusal(["command": "set", "key": "free.one"], verified: false))
        XCTAssertNotNil(rules.refusal(["command": "set", "key": "chatUnlock"], verified: true))
    }

    func testEveryOwnerRefusalReadsAsProtectedAndNoOtherDoes() throws {
        let rules = HostCommandRules.remoteGateway(userSettable: ["plain"], userSettablePrefixes: [])
        for (command, verified) in [
            (["command": "quit"], false), (["command": "set", "key": "chatUnlock"], true),
            (["command": "set", "key": "unlisted"], false),
        ] {
            let refusal = try XCTUnwrap(rules.refusal(command, verified: verified))
            XCTAssertTrue(HostCommandRules.isProtectedRefusal(try XCTUnwrap(refusal["reason"])))
        }
        let keyless = try XCTUnwrap(rules.refusal(["command": "set"], verified: true))
        XCTAssertFalse(HostCommandRules.isProtectedRefusal(try XCTUnwrap(keyless["reason"])))
        XCTAssertFalse(HostCommandRules.isProtectedRefusal(""))
    }

    func testOnlyARefusedSetHasAReason() {
        let set = ["command": "set"]
        XCTAssertEqual(HostCommandRules.refusedSetReason(set, result: ["status": "rejected", "reason": "invalid"]), "invalid")
        XCTAssertEqual(HostCommandRules.refusedSetReason(set, result: ["status": "not_saved"]), "")
        XCTAssertNil(HostCommandRules.refusedSetReason(set, result: ["status": "ok"]))
        XCTAssertNil(HostCommandRules.refusedSetReason(["command": "quit"], result: ["status": "rejected"]))
    }

    @MainActor
    func testASigningCommandBindsOrSignsWithTheSentenceOfItsOperation() async {
        let reasons = OwnerSigningReasons(bind: "b", device: "d", savePushKey: "s", removePushKey: "r")
        var asked: [String] = []
        var answers: [[String: String]] = []
        for op in ["join", "push.key:ab12", "push.key.clear", "bind"] {
            answers.append(await TestSigner.answer(["op": op], reasons: reasons) { reason in
                asked.append(reason)
                return ["status": "signed"]
            })
        }
        XCTAssertEqual(asked, ["d", "s", "r"])
        XCTAssertEqual(answers.prefix(3).map { $0["status"] }, ["signed", "signed", "signed"])
        // An incomplete bind is refused before any prompt, and is never handed on to be signed.
        XCTAssertEqual(answers.last, ["status": "rejected", "reason": "invalid"])
    }
    #endif
}
