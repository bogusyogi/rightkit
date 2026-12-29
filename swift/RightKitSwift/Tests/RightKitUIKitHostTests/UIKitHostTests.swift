#if os(iOS)
import Foundation
import RightKitSpeech
import Testing
import UIKit
@testable import RightKitUIKitHost

@Suite struct UIKitHostTests {
    @MainActor
    @Test func screenAwakeEnablesIdleTimerDuringWorkAndRestoresAfterwards() async {
        let original = UIApplication.shared.isIdleTimerDisabled
        defer { UIApplication.shared.isIdleTimerDisabled = original }

        UIApplication.shared.isIdleTimerDisabled = false
        var observedDuringWork = false

        await ScreenAwake.during {
            observedDuringWork = UIApplication.shared.isIdleTimerDisabled
        }

        #expect(observedDuringWork)
        #expect(!UIApplication.shared.isIdleTimerDisabled)
    }

    @MainActor
    @Test func backgroundTaskKeeperApplicationExecutesWorkAndProtectedDataReads() async {
        let keeper = BackgroundTaskKeeper.application(logName: "RightKitUIKitHostTests")
        let value = await keeper.withBackgroundTask(name: "unit-test") { 42 }
        #expect(value == 42)
        #expect(ProtectedData.isAvailable == UIApplication.shared.isProtectedDataAvailable)
    }
}
#endif
