#if canImport(Combine)
import Combine
import XCTest
import RightKitSystem

private let suite = "RightKitStoredSettingTests"

private enum Shade: String { case light, dark }

private final class Settings: ObservableObject {
    @Published var other = 0
    @RightKitStoredSetting("on", true, in: UserDefaults(suiteName: suite)!) var on: Bool
    @RightKitStoredSetting("size", 5, 1...10, in: UserDefaults(suiteName: suite)!) var size: Int
    @RightKitStoredSetting("age", 5, readWithin: 1...10, in: UserDefaults(suiteName: suite)!) var age: Int
    @RightKitStoredSetting("shade", .light, in: UserDefaults(suiteName: suite)!) var shade: Shade
    @RightKitStoredSetting("mode", "a", oneOf: ["a", "b"], in: UserDefaults(suiteName: suite)!) var mode: String
    @RightKitStoredSetting("version", in: UserDefaults(suiteName: suite)!) var version: String?
}

final class RightKitStoredSettingTests: XCTestCase {
    private let defaults = UserDefaults(suiteName: suite)!

    override func setUp() { defaults.removePersistentDomain(forName: suite) }
    override func tearDown() { defaults.removePersistentDomain(forName: suite) }

    func testReadsCheckAndClampWhatIsStored() {
        defaults.set(99, forKey: "size")
        defaults.set("neon", forKey: "shade")
        defaults.set("c", forKey: "mode")
        let settings = Settings()
        XCTAssertTrue(settings.on)
        XCTAssertEqual(settings.size, 10)
        XCTAssertEqual(settings.shade, .light)
        XCTAssertEqual(settings.mode, "a")
    }

    func testAReadOnlyRangeLeavesAWriteAsItIs() {
        defaults.set(99, forKey: "age")
        let settings = Settings()
        XCTAssertEqual(settings.age, 10)
        settings.age = 40
        XCTAssertEqual(settings.age, 40)
        XCTAssertEqual(defaults.integer(forKey: "age"), 40)
    }

    func testAWriteIsKeptAndPublishedOnce() {
        let settings = Settings()
        var seen: [Int] = []
        var changes = 0
        var held = Set<AnyCancellable>()
        settings.$size.sink { seen.append($0) }.store(in: &held)
        settings.objectWillChange.sink { changes += 1 }.store(in: &held)
        settings.size = 0
        settings.shade = .dark
        settings.version = "1"
        settings.version = nil
        XCTAssertEqual(seen, [5, 1])
        XCTAssertEqual(changes, 4)
        XCTAssertEqual(defaults.integer(forKey: "size"), 1)
        XCTAssertEqual(defaults.string(forKey: "shade"), "dark")
        XCTAssertNil(defaults.object(forKey: "version"))
    }
}
#endif
