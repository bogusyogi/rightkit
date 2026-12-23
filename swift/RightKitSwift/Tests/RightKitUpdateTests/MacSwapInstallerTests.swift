#if os(macOS)
import XCTest
@testable import RightKitUpdate

final class MacSwapInstallerTests: XCTestCase {
    private var root = URL(fileURLWithPath: "/")

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory
            .appendingPathComponent("rightkit-swap-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    private func makeApp(_ name: String, version: String, build: String) throws -> URL {
        let app = root.appendingPathComponent(name, isDirectory: true)
        let contents = app.appendingPathComponent("Contents", isDirectory: true)
        try FileManager.default.createDirectory(at: contents, withIntermediateDirectories: true)
        let info = ["CFBundleShortVersionString": version, "CFBundleVersion": build]
        try PropertyListSerialization.data(fromPropertyList: info, format: .xml, options: 0)
            .write(to: contents.appendingPathComponent("Info.plist"))
        return app
    }

    private func installer() -> MacSwapInstaller {
        let state = root.appendingPathComponent("state", isDirectory: true)
        return MacSwapInstaller(
            installURL: root.appendingPathComponent("Example.app", isDirectory: true),
            previousURL: root.appendingPathComponent("Example.previous.app", isDirectory: true),
            sidePrefix: ".Example-update-", stateFolder: { state })
    }

    func testSwapKeepsTheReplacedCopyOnceTheNewBuildRuns() throws {
        let subject = installer()
        _ = try makeApp("Example.app", version: "1.0.0", build: "1")
        let staged = try makeApp("staged.app", version: "1.1.0", build: "2")
        try subject.swapIn(staged) { _ in }
        XCTAssertEqual(MacSwapInstaller.buildKey(of: subject.installURL), "1.1.0+2")
        XCTAssertNil(subject.previousVersion)
    }

    func testAPreviousCopyThatIsAbsentIsReported() {
        XCTAssertThrowsError(try installer().stagePrevious(workDirectory: root) { _, _ in }) { error in
            XCTAssertEqual(error as? MacSwapFailure, .noPreviousCopy)
        }
    }

    func testAnOlderVersionIsNotStaged() {
        XCTAssertThrowsError(
            try installer().stage(
                image: root.appendingPathComponent("a.dmg"), workDirectory: root,
                version: "1.0.0", currentVersion: "1.0.0") { _ in }
        ) { error in
            XCTAssertEqual(error as? MacSwapFailure, .notNewer)
        }
    }
}
#endif
