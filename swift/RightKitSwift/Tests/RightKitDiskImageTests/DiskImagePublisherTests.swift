#if os(macOS)
import XCTest
@testable import RightKitDiskImage

@MainActor
final class DiskImagePublisherTests: XCTestCase {
    private let folder = FileManager.default.temporaryDirectory
        .appendingPathComponent("rightkit-publisher-\(UUID().uuidString)", isDirectory: true)

    private func app(at url: URL, destination: URL, differentPublisher: Bool) -> DiskImageApp {
        let installed = DiskImageInstalledCopy(url: destination, version: DiskImageVersion(short: "1.0", build: "1"))
        return DiskImageApp(
            mountURL: folder.appendingPathComponent("mount"), appURL: url,
            imageURL: folder.appendingPathComponent("Example.dmg"), imageID: nil,
            name: "Example", bundleID: "dev.rightkit.publisher-test",
            version: DiskImageVersion(short: "2.0", build: "2"),
            signatureValid: true, notarized: true, differentPublisher: differentPublisher,
            copies: [installed], nameTaken: false, destinationURL: destination)
    }

    /// The cards shown for a newer trusted image with update-without-asking on.
    private func cards(differentPublisher: Bool) -> [DiskImageInstallCard] {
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
                        differentPublisher: differentPublisher))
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
