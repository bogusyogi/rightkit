import XCTest
@testable import RightKitVaultProvider

final class VaultCopyStatusTests: XCTestCase {
    func testTheStatusTableMatchesTheHeader() {
        XCTAssertEqual(VaultCopyStatus.providerError(2), .needsApp(.notEnrolled))
        XCTAssertEqual(VaultCopyStatus.providerError(3), .needsApp(.vaultKeyMismatch))
        XCTAssertEqual(VaultCopyStatus.providerError(6), .recordNotFound)
        XCTAssertEqual(VaultCopyStatus.providerError(9), .recordNotFound)
        for refusal in [Int32(5), 7, 8, 10, 11, 12, 13] {
            if case .refused = VaultCopyStatus.providerError(refusal) { continue }
            XCTFail("status \(refusal) must be a refusal")
        }
    }
}
