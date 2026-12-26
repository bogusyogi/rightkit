import XCTest
@testable import RightKitApprovals

final class AttachmentDigestTests: XCTestCase {
    func testTheShortDigestIsTheFirstSixteenCharacters() {
        let attachment = StructuredOperation.Attachment(
            ref: "r", name: "a.jpg", mime: "image/jpeg", size: 1, sha256: "0123456789abcdef0123456789abcdef")
        XCTAssertEqual(attachment.shortDigest, "0123456789abcdef...")
    }
}
