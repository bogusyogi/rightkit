#if os(iOS)
import Foundation
import RightKitCloudSync
import UIKit
import XCTest
@testable import RightKitAgentClient

@MainActor
final class PushWakeDeviceTests: XCTestCase {
    func testAWakePushIsAnsweredAtOnceWithoutAFetch() {
        let payload = PushWakePayload(
            eventKey: "event", sessionKey: "session", computerKey: "computer",
            computerQueryName: "computer", urlScheme: "host")
        let coordinator = PushWakeCoordinator(payload: payload, host: .device(
            isOn: { true }, becomeDelegate: {}, computers: { [] }, activeBase: { nil },
            environment: "development", fallbackBundleID: "test.host", registrationFailed: {}))
        let templates = PromptTemplateSyncHost(
            store: PromptTemplateStore(
                defaultsKey: "t", tombstonesKey: "d",
                userDefaults: UserDefaults(suiteName: "rightkit.tests.wake.\(UUID().uuidString)")!),
            configuration: PromptTemplateSyncConfiguration(
                containerIdentifier: "iCloud.test", zoneName: "zone", subscriptionID: "subscription",
                enabledKey: "enabled", stateFileURL: FileManager.default.temporaryDirectory
                    .appendingPathComponent(UUID().uuidString), messages: SyncMessages()))
        var answer: UIBackgroundFetchResult?
        coordinator.receiveRemoteNotification(["event": "one"], templates: templates) { answer = $0 }
        XCTAssertEqual(answer, .noData)
    }
}
#endif
