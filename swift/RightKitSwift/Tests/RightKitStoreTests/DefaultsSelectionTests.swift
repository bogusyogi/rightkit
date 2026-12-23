import Foundation
import XCTest
@testable import RightKitStore

private enum Source: String { case phone, watch }

final class DefaultsSelectionTests: XCTestCase {
    private var suite = ""
    private var defaults = UserDefaults.standard

    override func setUp() {
        suite = NSTemporaryDirectory() + "rightkit.defaults-selection.\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)!
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suite)
    }

    func testEmptyOrUnknownSelectionReadsAsFallback() {
        let selection = DefaultsSelection<Source>(key: "s", fallback: [.phone, .watch])
        XCTAssertEqual(selection.load(from: defaults), [.phone, .watch])
        selection.save([.watch], to: defaults)
        XCTAssertEqual(selection.load(from: defaults), [.watch])
        defaults.set(["gone"], forKey: "s")
        XCTAssertEqual(selection.load(from: defaults), [.phone, .watch])
    }

    func testRetiredKeyMovesOnceAndNeverOverwrites() {
        defaults.set(true, forKey: "old")
        defaults.set(false, forKey: "new")
        RetiredDefaultsKeys.migrate(oldKey: "old", newKey: "new", remove: ["old"], completedKey: "done", defaults: defaults)
        XCTAssertFalse(defaults.bool(forKey: "new"))
        XCTAssertNil(defaults.object(forKey: "old"))
        XCTAssertTrue(defaults.bool(forKey: "done"))
    }

    func testLaunchArgumentForms() {
        let arguments = LaunchArguments(["app", "--step", "x", "--step=3", "--action=go"])
        XCTAssertEqual(arguments.value(for: "--step"), "x")
        XCTAssertEqual(arguments.intValue(for: "--step"), 3)
        XCTAssertEqual(arguments.value(for: "--action"), "go")
        XCTAssertTrue(arguments.contains("--action"))
        XCTAssertNil(arguments.value(for: "--missing"))
    }
}

final class PickedFileTextTests: XCTestCase {
    func testElapsedClockTruncatesAndKeepsMinutes() {
        XCTAssertEqual(ElapsedClock.minutesSeconds(65.9), "01:05")
        XCTAssertEqual(ElapsedClock.minutesSeconds(3_600), "60:00")
    }

    func testNonUTF8ReadsEmpty() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: url) }
        try Data([0xFF, 0xFE, 0x00]).write(to: url)
        XCTAssertEqual(try PickedFileText.read(url), "")
    }
}
