#if os(macOS)
import XCTest
@testable import RightKitSystem

final class RightKitAlertPresentationTests: XCTestCase {
    private let choices = RightKitAlertChoices(
        notifications: false, watchesSessions: false, announcesSessionEnd: false, sessionEndSound: true,
        announcesUsageReset: false, usageResetSound: false, announcesSessionLimit: false,
        announcesWeeklyLimit: false, limitSound: false, announcesDriveAlerts: false, driveSound: false)

    @MainActor
    func testSoundPlaysOnlyWhenTheSurfaceTookTheAlert() throws {
        let plan = try XCTUnwrap(RightKitAlertPlan.plan(.testNotice, choices))
        var played = 0
        plan.present(show: { false }, play: { played += 1 })
        XCTAssertEqual(played, 0)
        plan.present(show: { true }, play: { played += 1 })
        XCTAssertEqual(played, 1)
    }

    @MainActor
    func testAPreviewIsEitherTheBannerOrTheSoundAndTheSurface() {
        var given: [String] = []
        for prefersBanner in [true, false] {
            RightKitAlertDelivery(enabled: false, prefersBanner: prefersBanner).preview(
                sound: { given.append("sound") },
                show: { given.append("show") },
                banner: { given.append("banner") })
        }
        XCTAssertEqual(given, ["banner", "sound", "show"])
    }

    @MainActor
    func testTheSignalRunsTheHandlerInsteadOfEndingTheProcess() {
        let arrived = expectation(description: "handled")
        let source = RightKitTerminationSignal.observe(SIGUSR2) { arrived.fulfill() }
        kill(getpid(), SIGUSR2)
        wait(for: [arrived], timeout: 5)
        source.cancel()
    }
}
#endif
