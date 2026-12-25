#if os(iOS)
import FileProvider
import XCTest

@testable import RightKitFileProvider

final class FileProviderItemCapabilityTests: XCTestCase {
    func testAFileOffersOnlyWhatTheExtensionImplements() {
        let file = FileProviderItem(
            relativePath: "notes/todo.txt", isDirectory: false, fileSize: 1, modificationDate: nil, rootName: "ws")
        let capabilities = file.capabilities
        XCTAssertTrue(capabilities.contains(.allowsReading))
        XCTAssertTrue(capabilities.contains(.allowsWriting))
        XCTAssertFalse(capabilities.contains(.allowsDeleting))
        XCTAssertFalse(capabilities.contains(.allowsRenaming))
        XCTAssertFalse(capabilities.contains(.allowsReparenting))
    }
}
#endif
