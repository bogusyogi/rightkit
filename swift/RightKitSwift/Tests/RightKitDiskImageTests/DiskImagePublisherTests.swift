#if os(macOS)
import XCTest
@testable import RightKitDiskImage

@MainActor
final class DiskImagePublisherTests: XCTestCase {
    private let folder = FileManager.default.temporaryDirectory
        .appendingPathComponent("rightkit-publisher-\(UUID().uuidString)", isDirectory: true)

    private func app(at url: URL, destination: URL, differentPublisher: Bool,
                     publisherUnknown: Bool = false, refusedByRunningApp: Bool = false) -> DiskImageApp {
        let installed = DiskImageInstalledCopy(url: destination, version: DiskImageVersion(short: "1.0", build: "1"))
        return DiskImageApp(
            mountURL: folder.appendingPathComponent("mount"), appURL: url,
            imageURL: folder.appendingPathComponent("Example.dmg"), imageID: nil,
            name: "Example", bundleID: "dev.rightkit.publisher-test",
            version: DiskImageVersion(short: "2.0", build: "2"),
            signatureValid: true, notarized: true, differentPublisher: differentPublisher,
            publisherUnknown: publisherUnknown, refusedByRunningApp: refusedByRunningApp,
            copies: [installed], nameTaken: false, destinationURL: destination)
    }

    /// The cards shown for a newer trusted image with update-without-asking on.
    private func cards(differentPublisher: Bool, publisherUnknown: Bool = false,
                       refusedByRunningApp: Bool = false) -> [DiskImageInstallCard] {
        var shown: [DiskImageInstallCard] = []
        let host = DiskImageInstallHost(
            settings: {
                DiskImageInstallSettings(enabled: true, installNewWithoutAsking: true,
                                         updateWithoutAsking: true, trashDownload: false)
            },
            present: { card in
                if let card { shown.append(card) }
                return true
            },
            record: { _ in },
            arbiterNotice: { _ in },
            closeFinderWindows: { _ in },
            holdsNotices: { false },
            spawnSwap: { _, _ in },
            quitForSwap: {},
            installedCopyChanged: { false })
        let flow = DiskImageInstallFlow(
            engine: DiskImageEngine(selfInstallPrefix: "rightkit-test-", applicationsFolder: folder), host: host)
        flow.handle(app(at: folder.appendingPathComponent("image/Example.app"),
                        destination: folder.appendingPathComponent("Example.app"),
                        differentPublisher: differentPublisher, publisherUnknown: publisherUnknown,
                        refusedByRunningApp: refusedByRunningApp))
        return shown
    }

    func testAnotherPublishersNewerAppIsAskedAboutAndNotInstalled() {
        let shown = cards(differentPublisher: true)

        XCTAssertEqual(shown.count, 1)
        guard case .question(_, let choice, let warning) = shown.first else {
            return XCTFail("expected a question")
        }
        XCTAssertEqual(choice, .replace)
        XCTAssertEqual(warning, .differentPublisher)
    }

    func testTheSamePublishersNewerAppStillUpdatesWithoutAsking() {
        guard case .working = cards(differentPublisher: false).first else {
            return XCTFail("expected the install to start")
        }
    }

    func testACopyOfUnknownPublisherIsAskedAboutAndNotReplaced() {
        let shown = cards(differentPublisher: false, publisherUnknown: true)

        XCTAssertEqual(shown.count, 1)
        guard case .question(_, let choice, let warning) = shown.first else {
            return XCTFail("expected a question")
        }
        XCTAssertEqual(choice, .replace)
        XCTAssertNil(warning)
    }

    func testAnImageTheRunningAppRefusesIsNotOfferedAsAReplacement() {
        let shown = cards(differentPublisher: true, refusedByRunningApp: true)

        XCTAssertEqual(shown.count, 1)
        guard case .cannotReplaceItself = shown.first else { return XCTFail("expected no offer to replace") }
    }

    /// A bundle with this test's bundle id: unsigned, or carrying another program's signed executable.
    private func makeApp(_ path: String, executable: URL? = nil) throws -> URL {
        let fm = FileManager.default
        let app = folder.appendingPathComponent(path)
        let macOS = app.appendingPathComponent("Contents/MacOS")
        try fm.createDirectory(at: macOS, withIntermediateDirectories: true)
        var info = ["CFBundleIdentifier": "dev.rightkit.publisher-test"]
        if let executable {
            try fm.copyItem(at: executable, to: macOS.appendingPathComponent(executable.lastPathComponent))
            info["CFBundleExecutable"] = executable.lastPathComponent
        }
        try (info as NSDictionary).write(to: app.appendingPathComponent("Contents/Info.plist"))
        return app
    }

    func testAnUnsignedInstalledCopyIsReportedAsOfUnknownPublisher() throws {
        defer { try? FileManager.default.removeItem(at: folder) }
        _ = try makeApp("Example.app")
        let image = try makeApp("image/Example.app")
        let engine = DiskImageEngine(selfInstallPrefix: "rightkit-test-", applicationsFolder: folder)

        let described = engine.describe(image, on: folder.appendingPathComponent("image"),
                                        image: folder.appendingPathComponent("Example.dmg"))

        XCTAssertEqual(described.copies.count, 1)
        XCTAssertTrue(described.publisherUnknown)
        XCTAssertFalse(described.differentPublisher)
    }

    func testACopyThatLostItsTeamAfterTheImageWasReadIsReplacedOnlyWhenAsked() async throws {
        let fm = FileManager.default
        defer { try? fm.removeItem(at: folder) }
        _ = try makeApp("Example.app")
        let image = try makeApp("image/Example 2.app")
        let engine = DiskImageEngine(selfInstallPrefix: "rightkit-test-", applicationsFolder: folder)
        // Neither publisher flag is set: the copy still named its team when the image was read.
        let read = DiskImageApp(
            mountURL: folder.appendingPathComponent("mount"), appURL: image,
            imageURL: folder.appendingPathComponent("Example.dmg"), imageID: nil,
            name: "Example", bundleID: "dev.rightkit.publisher-test",
            version: DiskImageVersion(short: "2.0", build: "2"),
            signatureValid: false, notarized: false, differentPublisher: false,
            publisherUnknown: false, refusedByRunningApp: false,
            copies: [], nameTaken: false, destinationURL: folder.appendingPathComponent("Example 2.app"))
        // Nothing can be moved out of a locked folder, so an install that passes verification stops at
        // the Trash step and nothing leaves the temporary folder.
        try fm.setAttributes([.posixPermissions: 0o555], ofItemAtPath: folder.path)
        defer { try? fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: folder.path) }

        let unasked = await engine.install(read, replacing: true, trashDownload: false,
                                           control: DiskImageInstallControl())
        let asked = await engine.install(read, replacing: true, trashDownload: false,
                                         control: DiskImageInstallControl(), askedToReplace: true)

        guard case .failed(.verification) = unasked.outcome else {
            return XCTFail("a copy with no team was to be replaced without a question")
        }
        guard case .failed(.replace) = asked.outcome else {
            return XCTFail("the replacement the user chose did not pass verification")
        }
    }

    /// The running copy here is a stand-in in a temporary folder, signed with a real app's executable.
    func testDescribeReportsAnImageTheRunningAppRefuses() throws {
        let signed = try developerIDApp()
        let executable = try XCTUnwrap(Bundle(url: signed.url)?.executableURL)
        defer { try? FileManager.default.removeItem(at: folder) }
        let running = try makeApp("Example.app", executable: executable)
        let image = try makeApp("image/Example 2.app")
        let mount = folder.appendingPathComponent("image")
        let dmg = folder.appendingPathComponent("Example.dmg")
        var engine = DiskImageEngine(selfInstallPrefix: "rightkit-test-", applicationsFolder: folder)

        let notRunning = engine.describe(image, on: mount, image: dmg)
        engine.runningApp = running
        let described = engine.describe(image, on: mount, image: dmg)

        XCTAssertTrue(notRunning.differentPublisher)
        XCTAssertFalse(notRunning.refusedByRunningApp)
        XCTAssertTrue(described.refusedByRunningApp)
    }

    /// Needs an installed Developer ID app; it is only read.
    private func developerIDApp() throws -> (url: URL, team: String) {
        let engine = DiskImageEngine(selfInstallPrefix: "rightkit-test-")
        let apps = (try? FileManager.default.contentsOfDirectory(
            at: engine.applicationsFolder, includingPropertiesForKeys: nil)) ?? []
        for url in apps where url.pathExtension == "app" {
            if let team = engine.teamIdentifier(of: url), engine.gatekeeperNotarizes(url, control: nil) {
                return (url, team)
            }
        }
        throw XCTSkip("no notarized Developer ID app in /Applications")
    }

    func testAnInstalledDeveloperIDAppMatchesItsOwnTeamAndNoOther() throws {
        let installed = try developerIDApp()
        let engine = DiskImageEngine(selfInstallPrefix: "rightkit-test-")

        XCTAssertTrue(engine.isSigned(installed.url, byTeam: installed.team))
        XCTAssertFalse(engine.isSigned(installed.url, byTeam: "0000000000"))
    }

    /// The running copy here is a stand-in in a temporary folder, signed with a real app's executable.
    func testAnImageNamedDifferentlyNeverReplacesTheRunningAppOfAnotherTeam() async throws {
        let fm = FileManager.default
        let signed = try developerIDApp()
        let executable = try XCTUnwrap(Bundle(url: signed.url)?.executableURL)
        defer { try? fm.removeItem(at: folder) }
        let running = try makeApp("Example.app", executable: executable)
        let image = try makeApp("image/Example 2.app")
        var engine = DiskImageEngine(selfInstallPrefix: "rightkit-test-", applicationsFolder: folder)
        engine.runningApp = running
        XCTAssertEqual(engine.teamIdentifier(of: running), signed.team)
        let destination = folder.appendingPathComponent("Example 2.app")
        let other = DiskImageApp(
            mountURL: folder.appendingPathComponent("mount"), appURL: image,
            imageURL: folder.appendingPathComponent("Example.dmg"), imageID: nil,
            name: "Example", bundleID: "dev.rightkit.publisher-test",
            version: DiskImageVersion(short: "2.0", build: "2"),
            signatureValid: false, notarized: false, differentPublisher: true,
            publisherUnknown: false, refusedByRunningApp: true,
            copies: [], nameTaken: false, destinationURL: destination)

        let result = await engine.install(other, replacing: true, trashDownload: false,
                                          control: DiskImageInstallControl())

        for old in result.replaced { try? fm.removeItem(at: old.inTrash) }
        guard case .failed(.verification) = result.outcome else {
            return XCTFail("another publisher's app took the running app's place")
        }
        XCTAssertTrue(fm.fileExists(atPath: running.path))
        XCTAssertFalse(fm.fileExists(atPath: destination.path))
    }

    /// Needs an installed app with a developer team; nothing is written to it.
    func testAnAppIsNeverReplacedByItselfFromAnotherPublisher() async throws {
        let fm = FileManager.default
        let engine = DiskImageEngine(selfInstallPrefix: "rightkit-test-")
        let installed = (try? fm.contentsOfDirectory(at: engine.applicationsFolder, includingPropertiesForKeys: nil))?
            .first { $0.pathExtension == "app" && engine.teamIdentifier(of: $0) != nil }
        guard let destination = installed else { throw XCTSkip("no app signed by a developer team in /Applications") }

        let image = folder.appendingPathComponent("image/Example.app")
        try fm.createDirectory(at: image.appendingPathComponent("Contents"), withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: folder) }
        let info: NSDictionary = ["CFBundleIdentifier": "dev.rightkit.publisher-test"]
        try info.write(to: image.appendingPathComponent("Contents/Info.plist"))
        let unsigned = DiskImageApp(
            mountURL: folder.appendingPathComponent("mount"), appURL: image,
            imageURL: folder.appendingPathComponent("Example.dmg"), imageID: nil,
            name: "Example", bundleID: "dev.rightkit.publisher-test",
            version: DiskImageVersion(short: "2.0", build: "2"),
            signatureValid: false, notarized: false, differentPublisher: true,
            publisherUnknown: false, refusedByRunningApp: true,
            copies: [], nameTaken: false, destinationURL: destination)

        let result = await engine.prepareSelfReplacement(
            unsigned, trashDownload: false, control: DiskImageInstallControl())

        guard case .failed(.verification) = result.outcome else {
            if let work = result.workDirectory { try? fm.removeItem(at: work) }
            return XCTFail("another publisher's app was staged as the replacement")
        }
    }
}
#endif
