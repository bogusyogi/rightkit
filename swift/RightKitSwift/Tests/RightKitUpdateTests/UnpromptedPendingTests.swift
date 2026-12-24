#if os(macOS)
import Combine
import XCTest
@testable import RightKitUpdate

final class UnpromptedPendingTests: XCTestCase {
    @MainActor
    func testAWaitingUpdateIsMarkedOnlyWhileNoPromptSaysSo() async throws {
        let suite = "rightkit.tests.unprompted.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let release = MacUpdateRelease(
            tag: "v2.0.0", notes: "", page: nil,
            asset: .init(name: "a.dmg", url: URL(fileURLWithPath: "/a.dmg"), size: 1, sha256: "00"))
        let flow = MacAppUpdateFlow(host: .init(
            currentVersion: "1.0.0", runningBuildKey: "1.0.0+1",
            installLocation: URL(fileURLWithPath: "/nonexistent.app"),
            isFixedInstall: { true },
            checksAutomatically: { false },
            fetch: { _ in .fresh(release, etag: nil) },
            download: { _, directory, _ in directory },
            makeWorkDirectory: { FileManager.default.temporaryDirectory },
            stage: { image, _, _, _ in image },
            replace: { _, _ in },
            stagePrevious: { $0 },
            spawnRelaunch: { _, _ in },
            finishPendingSwap: { _ in },
            installedBuildKey: { nil },
            terminate: {},
            summary: { $0 },
            words: { _ in "" },
            installFailed: { _ in }
        ), defaults: defaults)

        var marks: [Bool] = []
        let prompted = expectation(description: "prompted")
        let watching = flow.unpromptedPending.sink { mark in
            marks.append(mark)
            if marks.count == 3 { prompted.fulfill() }
        }
        flow.checkNow()
        await fulfillment(of: [prompted], timeout: 5)
        flow.respond(.later)

        XCTAssertEqual(marks, [false, true, false, true])
        watching.cancel()
    }
}
#endif
