import Foundation
import XCTest
@testable import RightKitRemoteDesktopHost

final class RightKitRemoteDesktopRulesTests: XCTestCase {
    func testEncodedSizeFitsWithoutUpscaling() {
        let retina = RightKitRemoteDesktopRules.encodedSize(pixelWidth: 3024, pixelHeight: 1964, maximumHeight: 1080)
        XCTAssertEqual([retina.width, retina.height], [1662, 1080])
        let wide = RightKitRemoteDesktopRules.encodedSize(pixelWidth: 5120, pixelHeight: 1440, maximumHeight: 1080)
        XCTAssertEqual([wide.width, wide.height], [1920, 540])
        let small = RightKitRemoteDesktopRules.encodedSize(pixelWidth: 1024, pixelHeight: 768, maximumHeight: 1080)
        XCTAssertEqual([small.width, small.height], [1024, 768])
    }

    func testPointStaysOnASecondaryDisplay() throws {
        let corner = try XCTUnwrap(RightKitRemoteDesktopRules.point(
            x: 2, y: -1, originX: -1920, originY: 100, width: 1920, height: 1080))
        XCTAssertEqual([corner.x, corner.y], [-1, 100])
        XCTAssertNil(RightKitRemoteDesktopRules.point(x: .nan, y: 0, originX: 0, originY: 0, width: 10, height: 10))
    }

    func testAnnexBPutsStartCodesAndRefusesATruncatedUnit() {
        let out = RightKitRemoteDesktopRules.annexB(avcc: [0, 2, 0x65, 0xAA], lengthSize: 2, parameterSets: [[0x67]])
        XCTAssertEqual(out, Data([0, 0, 0, 1, 0x67, 0, 0, 0, 1, 0x65, 0xAA]))
        XCTAssertNil(RightKitRemoteDesktopRules.annexB(avcc: [0, 3, 0x65], lengthSize: 2, parameterSets: []))
    }

    func testTheUnlockIsToldUntilTheSessionEnds() {
        var watch = RightKitRemoteDesktopLockWatch()
        XCTAssertNil(watch.observe(locked: true))
        watch.sessionBegan()
        XCTAssertNil(watch.observe(locked: false))
        XCTAssertEqual(watch.observe(locked: true), true)
        watch.sessionBegan()
        XCTAssertNil(watch.observe(locked: true))
        XCTAssertEqual(watch.observe(locked: false), false)
        watch.sessionEnded()
        XCTAssertNil(watch.observe(locked: true))
    }

    func testHeldInputIsReleasedOnceWithModifiersLast() {
        var held = RightKitRemoteDesktopHeld()
        XCTAssertTrue(held.key(55, down: true))
        XCTAssertTrue(held.key(8, down: true))
        XCTAssertTrue(held.button(.left, down: true))
        XCTAssertFalse(held.key(9, down: false))
        let first = held.drain()
        XCTAssertEqual(first.keys, [8, 55])
        XCTAssertEqual(first.buttons, [.left])
        XCTAssertTrue(held.drain().keys.isEmpty)
        XCTAssertFalse(held.button(.left, down: false))
    }
}
