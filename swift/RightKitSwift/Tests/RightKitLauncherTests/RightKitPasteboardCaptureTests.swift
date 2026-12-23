import XCTest
@testable import RightKitLauncher

final class RightKitPasteboardCaptureTests: XCTestCase {
    private var all: RightKitPasteboardCapture.Options {
        .init(blockedTypes: RightKitPasteboardCapture.privateTypes, files: true, images: true, rich: true)
    }

    private func shape(_ types: Set<String>, _ options: RightKitPasteboardCapture.Options)
        -> RightKitPasteboardCapture.Shape? {
        RightKitPasteboardCapture.shape(types: types, options: options)
    }

    func testPrivateValuesAreNotKept() {
        XCTAssertNil(shape(["public.utf8-plain-text", "org.nspasteboard.ConcealedType"], all))
    }

    func testFormattedTextWithAPictureIsRich() {
        XCTAssertEqual(shape(["public.png", "public.utf8-plain-text", "public.html"], all), .rich)
        XCTAssertEqual(shape(["public.png", "public.utf8-plain-text"], all), .image)
    }

    func testRichTurnedOffKeepsPlainText() {
        var options = all
        options.rich = false
        XCTAssertEqual(shape(["public.utf8-plain-text", "public.rtf"], options), .text)
    }
}
