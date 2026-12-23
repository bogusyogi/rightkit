import XCTest
@testable import RightKitStore

final class SharedModelGroupTests: XCTestCase {
    /// A refused name throws before the container is looked up, so nothing is created.
    func testDirectoryRejectsTraversal() {
        for name in ["..", "a/b"] {
            XCTAssertThrowsError(try SharedModelGroup.directory(named: name)) {
                XCTAssertEqual($0 as? SharedModelGroupError, .invalidName(name))
            }
        }
    }
}
