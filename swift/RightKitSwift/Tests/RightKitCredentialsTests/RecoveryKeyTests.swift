#if !os(watchOS)
import XCTest
@testable import RightKitCredentials

final class RecoveryKeyTests: XCTestCase {
    func testGeneratedKeyIsFiveGroupsAndValid() {
        let key = RecoveryKeyStore.generateRecoveryKey()
        XCTAssertEqual(key.split(separator: "-").map(\.count), [4, 4, 4, 4, 4])
        XCTAssertTrue(RecoveryKeyStore.isValidRecoveryKey(key))
    }

    func testRejectsShortAndAmbiguousInput() {
        XCTAssertFalse(RecoveryKeyStore.isValidRecoveryKey("ABC-234"))
        XCTAssertFalse(RecoveryKeyStore.isValidRecoveryKey("ABCD-0O1I"))
        XCTAssertTrue(RecoveryKeyStore.isValidRecoveryKey("abcd-2345"))
    }
}
#endif
