#if canImport(CryptoKit) && canImport(LocalAuthentication) && !os(watchOS)
import XCTest
@testable import RightKitApprovals

final class ApprovalTests: XCTestCase {
    func testSigningMessageFramesEveryFieldInOrder() {
        let builder = ApprovalProofBuilder(domain: "d", deviceKey: ApprovalDeviceKey(applicationTag: Data("t".utf8)))
        let binding = ApprovalBinding(
            approvalId: "a", sessionId: "s", workspaceId: "w", kind: "k", effectDigest: "e",
            destination: "x", revision: 2, expiresMs: 9, displayDigest: "h")
        var expected = Data()
        for part in ["d", "c", "a", "s", "w", "k", "approve", "e", "h", "x", "2", "n", "5", "9"] {
            expected.append(contentsOf: [UInt8(part.utf8.count), 0, 0, 0, 0, 0, 0, 0])
            expected.append(contentsOf: Array(part.utf8))
        }
        XCTAssertEqual(
            builder.signingMessage(binding: binding, computerDevice: "c", nonce: "n", issuedMs: 5), expected)
    }

    func testByReferenceDisplayIsRefused() throws {
        let card = try JSONDecoder().decode(
            PendingApprovalCard.self,
            from: Data(#"{"approvalId":"a","workspaceId":"w","kind":"k","effectDigest":"e","destination":"x","revision":1,"expiresMs":2,"display":{"digest":"h","byReference":true}}"#.utf8))
        XCTAssertThrowsError(try card.binding(session: "s")) {
            XCTAssertEqual($0 as? ApprovalRefusal, .displayTooLarge)
        }
    }

    func testSettingsChangeIsTakenOnlyWhenItsActionIsTheHashOfTheShownValue() {
        let words = OwnerSettingsWords(
            on: "on", off: "off", emptyList: "none", items: { "\($0) items" }, reason: { "\($0): \($1)" })
        var command: [String: Any] = [
            "kind": "settings", "challenge": String(repeating: "0a", count: 16), "client": "engine:a.b", "key": "quiet",
            "label": " Quiet ", "value": ["a\"b", true, 3] as [Any],
            "action": "776de34af417717f27cf0b87e8f64cc16c9a05a574c47dc776deb9b0c8f950ed",
        ]
        let change = OwnerSettingsChange.parse(command, domain: "example.settings.v1", words: words)
        XCTAssertEqual(change?.reason, "Quiet [quiet]: 3 items: \u{201C}a\"b\u{201D}, on, 3")
        XCTAssertNil(OwnerSettingsChange.parse(command, domain: "other", words: words))
        command["value"] = ["a\"b", false, 3] as [Any]
        XCTAssertNil(OwnerSettingsChange.parse(command, domain: "example.settings.v1", words: words))
    }

    func testOnlyOrdinaryOperationsOfferScopeWideGrants() {
        XCTAssertEqual(ApprovalClass.ordinary.grants, [.once, .conversation, .alwaysHere])
        for risky in [ApprovalClass.publication, .destruction, .spend, .running] {
            XCTAssertEqual(risky.grants, [.once])
        }
    }

    func testGuestSenderLabel() {
        func label(_ name: String, _ role: String) -> String {
            ChatConfirmRequest(
                id: "i", messageID: "m", senderName: name, senderDeviceID: "d", senderRole: role, chat: "c",
                summary: "s", requestedMs: 1, expires: .now, payloadHash: "h").senderLabel(guest: "cloud")
        }
        XCTAssertEqual(label("Jo (cloud)", "guest"), "Jo (cloud)")
        XCTAssertEqual(label("Jo", "owner"), "Jo (owner)")
    }

    func testMandateRowsSkipEmptyFields() throws {
        let operation = StructuredOperation(canonical: #"{"app":"pay","action":"mandate.exceeded","target":{"computer":"c"},"params":{"requested":"1200","currency":"EUR","cumulative_limit":"1000","period":"day","payee":"Shop"}}"#)
        let rows = try XCTUnwrap(MandateExceeded(operation)).rows
        XCTAssertEqual(rows.map(\.field), [.payee, .requested, .cumulativeLimit(period: "day")])
        XCTAssertEqual(rows.map(\.value), ["Shop", "1200 EUR", "1000 EUR"])
    }

    func testKeyFailuresTakeTheHostsWordsAndOtherErrorsNone() {
        let store = ApprovalKeyStore(
            applicationTag: Data("test.key".utf8), passwordNamespace: "test.password",
            rememberKeyPrefix: "test.remember.", failureText: { "\($0)" })
        XCTAssertEqual(store.failureMessage(for: ApprovalKeyStore.Failure.cancelled), "cancelled")
        XCTAssertNil(store.failureMessage(for: CancellationError()))
    }
}
#endif
