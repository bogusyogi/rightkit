import XCTest
@testable import RightKitMeshClient

private struct Cancelled: Error {}
private struct Other: LocalizedError { var errorDescription: String? { "other" } }

private struct WordedSigner: ApprovalSigning {
    var isEnrolled: Bool { true }
    func sign(_ message: Data, reason: String) async throws -> Data { Data() }
    func publicKeyData() throws -> Data { Data() }
    func keyID(of publicKey: Data) -> String { "" }
    func failureMessage(for error: any Error) -> String? { error is Cancelled ? "Not confirmed." : nil }
}

final class ApprovalWordsTests: XCTestCase {
    func testAKeyFailureIsSaidInTheSignersWords() {
        XCTAssertEqual(WordedSigner().words(for: Cancelled()), "Not confirmed.")
        XCTAssertEqual(WordedSigner().words(for: Other()), "other")
    }
}
