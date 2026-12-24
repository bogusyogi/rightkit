#if os(macOS)
import XCTest
@testable import RightKitClipboardStore

final class ClipboardStripRulesTests: XCTestCase {
    private func item(_ kind: ClipKind, preview: String = "p") -> ClipItem {
        ClipItem(id: "i", kind: kind, preview: preview, createdAt: 0, lastUsedAt: 0)
    }

    func testSizeReadingByKind() {
        var text = ClipCard(item: item(.text, preview: "abc"), appColour: "#000000")
        XCTAssertEqual(text.sizeReading, .characters(3))
        text.item.meta.chars = 9
        XCTAssertEqual(text.sizeReading, .characters(9))
        XCTAssertEqual(ClipCard(item: item(.colour), appColour: "").sizeReading, .nothing)
        var file = ClipCard(item: item(.file), appColour: "")
        file.item.size = 12
        XCTAssertEqual(file.sizeReading, .bytes(12))
    }

    func testPreviewSourceReadsOnlyWhatItsKindShows() {
        var reads = 0
        let code = ClipPreviewSource(item: item(.code), textLimit: 100, text: { "a\nb\nc" },
                                     files: { reads += 1; return [] }, image: { reads += 1; return nil })
        XCTAssertEqual(code.text, "a\nb\nc")
        XCTAssertEqual(code.lines, 3)
        XCTAssertEqual(reads, 0)
        let image = ClipPreviewSource(item: item(.image), textLimit: 100, text: { nil }, files: { [] }, image: { nil })
        XCTAssertEqual(image.pixelSize, CGSize(width: 4, height: 3))
        let files = ClipPreviewSource(item: item(.file), textLimit: 100, text: { nil }, files: { ["/a", "/b"] },
                                      image: { nil })
        XCTAssertEqual(files.text, "/a\n/b")
        XCTAssertEqual(files.fileCount, 1)
    }

    func testMenuOffersWhatTheItemCanDo() {
        let plain = ClipCardCommand.menu(for: item(.text), inBoard: false, boards: [])
        XCTAssertEqual(plain, [.paste(plain: false), .paste(plain: true), .copy, .preview, .divider,
                               .pin(pinned: false), .boards([]), .divider, .delete])
        let file = ClipCardCommand.menu(for: item(.file), inBoard: true, boards: [])
        XCTAssertTrue(file.contains(.removeFromBoard))
        XCTAssertTrue(file.contains(.open(reveals: true)))
        XCTAssertTrue(ClipCardCommand.menu(for: item(.image), inBoard: false, boards: [])
            .contains(.screenshot(kept: false)))
    }

    func testLineTitleNamesWhatTheItemHolds() {
        var image = item(.image)
        XCTAssertEqual(image.lineTitle(kindName: "Image") { $0.map { "\($0.width)x\($0.height)" } ?? "none" }, "none")
        image.meta.width = 2
        image.meta.height = 3
        XCTAssertEqual(image.lineTitle(kindName: "Image") { $0.map { "\($0.width)x\($0.height)" } ?? "none" }, "2x3")
        var file = item(.file)
        file.meta.names = ["a.txt"]
        XCTAssertEqual(file.lineTitle(kindName: "File") { _ in "" }, "a.txt")
        XCTAssertEqual(item(.text, preview: "first\nsecond").lineTitle(kindName: "Text") { _ in "" }, "first")
        XCTAssertEqual(item(.text, preview: " ").lineTitle(kindName: "Text") { _ in "" }, "Text")
    }

    func testAdditivePickNeedsCommandOrShift() {
        XCTAssertTrue(ClipStripSession.isAdditivePick(.command))
        XCTAssertTrue(ClipStripSession.isAdditivePick(.shift))
        XCTAssertFalse(ClipStripSession.isAdditivePick(.option))
    }
}
#endif
