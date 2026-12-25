import XCTest
@testable import RightKitDictationLifecycle

@MainActor
private final class Host {
    var log: [String] = []
    var onboarded = true
    var syncEnabled = true
    var launchShortcut = true
    var ids = ["a"]
    var reviewDue = false
    var holdModelSetup = false
    var heldModelSetup: CheckedContinuation<Void, Never>?

    var steps: DictationLifecycleSteps<String> {
        DictationLifecycleSteps(
            recordHydrationDeferred: { self.log.append("deferred") },
            isOnboardingComplete: { self.onboarded },
            mayRunShortcutAtLaunch: { self.launchShortcut },
            warm: { self.log.append("warm:\($0.rawValue)") },
            migrateDefaults: { self.log.append("migrate") },
            finishModelSetup: {
                self.log.append("model")
                if self.holdModelSetup {
                    await withCheckedContinuation { self.heldModelSetup = $0 }
                }
            },
            consumePendingShare: { self.log.append("share") },
            recordSyncGate: { self.log.append("gate:\($0)") },
            isSyncEnabled: { self.syncEnabled },
            syncTranscripts: { self.log.append("sync") },
            rehydrate: { self.log.append("rehydrate") },
            transcriptIDs: { self.ids },
            refreshInsights: { self.log.append("insights") },
            refreshDevices: { self.log.append("devices") },
            prepareHaptics: { self.log.append("haptics") },
            presentRequestedScreen: { self.log.append("screen") },
            runPendingShortcut: { self.log.append("shortcut") },
            refreshMicrophonePermission: { self.log.append("microphone") },
            recordReviewSuccess: {
                self.log.append("success")
                return self.reviewDue
            },
            requestReview: { self.log.append("review") }
        )
    }
}

@MainActor
final class DictationLifecycleFlowTests: XCTestCase {
    private let launchOrder = [
        "warm:launch", "migrate", "model", "share", "gate:true", "sync", "rehydrate",
        "insights", "devices", "haptics", "screen", "shortcut",
    ]

    func testForegroundRunsInOrderAndOnlyOnce() async {
        let host = Host()
        let flow = DictationLifecycleFlow<String>()
        await flow.foregroundTask(isActive: true, reducedResources: false, steps: host.steps)
        XCTAssertEqual(host.log, launchOrder)
        XCTAssertTrue(flow.isHydrated)
        await flow.foregroundTask(isActive: true, reducedResources: false, steps: host.steps)
        XCTAssertEqual(host.log, launchOrder)
    }

    func testNothingRunsWhileInactive() async {
        let host = Host()
        let flow = DictationLifecycleFlow<String>()
        await flow.foregroundTask(isActive: false, reducedResources: false, steps: host.steps)
        flow.sceneChanged(isActive: false, reducedResources: false, steps: host.steps)
        XCTAssertEqual(host.log, ["deferred"])
        XCTAssertFalse(flow.isHydrated)
    }

    func testReducedResourcesSkipWarmingAndInsights() async {
        let host = Host()
        host.syncEnabled = false
        host.launchShortcut = false
        let flow = DictationLifecycleFlow<String>()
        await flow.foregroundTask(isActive: true, reducedResources: true, steps: host.steps)
        XCTAssertEqual(host.log, [
            "migrate", "model", "share", "gate:false", "rehydrate", "devices", "haptics", "screen",
        ])
        host.log = []
        flow.resourcePressureChanged(reducedResources: true, steps: host.steps)
        XCTAssertEqual(host.log, [])
        flow.resourcePressureChanged(reducedResources: false, steps: host.steps)
        XCTAssertEqual(host.log, ["warm:resource_pressure_cleared", "insights"])
    }

    func testACancelledTaskStillCompletesHydration() async {
        let host = Host()
        host.holdModelSetup = true
        let flow = DictationLifecycleFlow<String>()
        let task = Task { @MainActor in
            await flow.foregroundTask(isActive: true, reducedResources: false, steps: host.steps)
        }
        while host.heldModelSetup == nil { await Task.yield() }
        task.cancel()
        XCTAssertFalse(flow.isHydrated)
        host.heldModelSetup?.resume()
        await task.value
        XCTAssertTrue(flow.isHydrated)
        XCTAssertEqual(host.log, launchOrder)
    }

    func testSceneActiveRunsImmediateStepsInOrderAndStartsTheRest() async {
        let host = Host()
        let flow = DictationLifecycleFlow<String>()
        flow.sceneChanged(isActive: true, reducedResources: false, steps: host.steps)
        XCTAssertEqual(host.log, ["warm:scene_active", "share", "devices", "insights", "microphone"])
        while host.log.count < 9 { await Task.yield() }
        XCTAssertEqual(Array(host.log.dropFirst(5)), ["model", "rehydrate", "sync", "shortcut"])
    }

    func testAForcedHomeRunsAQueuedShortcutBeforeSetupIsDone() async {
        let host = Host()
        host.onboarded = false
        host.launchShortcut = false
        var steps = host.steps
        steps.isHomeForced = { true }
        let flow = DictationLifecycleFlow<String>()
        await flow.foregroundTask(isActive: true, reducedResources: true, steps: steps)
        XCTAssertEqual(host.log.filter { $0 == "shortcut" }.count, 1)
        host.log = []
        flow.sceneChanged(isActive: true, reducedResources: true, steps: steps)
        for _ in 0..<1_000 where !host.log.contains("shortcut") { await Task.yield() }
        XCTAssertEqual(host.log.filter { $0 == "shortcut" }.count, 1)
    }

    func testOnlyNewTranscriptsCountTowardAReview() async {
        let host = Host()
        let flow = DictationLifecycleFlow<String>()
        await flow.foregroundTask(isActive: true, reducedResources: false, steps: host.steps)
        host.log = []
        flow.transcriptsChanged(["a"], reducedResources: true, steps: host.steps)
        XCTAssertEqual(host.log, [])
        flow.transcriptsChanged(["a", "b"], reducedResources: true, steps: host.steps)
        XCTAssertEqual(host.log, ["success"])
        host.log = []
        host.reviewDue = true
        flow.transcriptsChanged(["a", "b", "c"], reducedResources: false, steps: host.steps)
        XCTAssertEqual(host.log, ["insights", "success", "review"])
    }

    func testHistoryLoadedBeforeTheBaselineDoesNotCountTowardAReview() async {
        let host = Host()
        host.holdModelSetup = true
        let flow = DictationLifecycleFlow<String>()
        let task = Task { @MainActor in
            await flow.foregroundTask(isActive: true, reducedResources: true, steps: host.steps)
        }
        while host.heldModelSetup == nil { await Task.yield() }
        host.ids = ["a", "b"]
        flow.transcriptsChanged(host.ids, reducedResources: true, steps: host.steps)
        XCTAssertFalse(host.log.contains("success"))

        host.heldModelSetup?.resume()
        await task.value
        flow.transcriptsChanged(["a", "b", "c"], reducedResources: true, steps: host.steps)

        XCTAssertEqual(host.log.filter { $0 == "success" }.count, 1)
    }

    func testOnboardingAndModelRequirement() async {
        let host = Host()
        let flow = DictationLifecycleFlow<String>()
        flow.onboardingChanged(isComplete: false, steps: host.steps)
        flow.onboardingChanged(isComplete: true, steps: host.steps)
        while host.log.isEmpty { await Task.yield() }
        XCTAssertEqual(host.log, ["shortcut"])
        var calls: [String] = []
        for (needsModel, onboarded) in [(false, true), (true, false), (true, true)] {
            flow.modelRequirementChanged(
                needsModel: needsModel,
                consume: { calls.append("consume") },
                isOnboardingComplete: { onboarded },
                reopenOnboarding: { calls.append("reopen") })
        }
        XCTAssertEqual(calls, ["consume", "consume", "reopen"])
    }

    func testToastOnlyWhenADownloadOrValidationEnds() {
        let flow = DictationLifecycleFlow<String>()
        func toast(_ previous: String, _ phase: String) -> [String] {
            var shown: [String] = []
            flow.modelPhaseChanged(
                from: previous, to: phase,
                downloading: "downloading", validating: "validating", ready: "ready", failed: "failed",
                installed: { shown.append("installed") },
                installFailed: { shown.append("failed") })
            return shown
        }
        XCTAssertEqual(toast("downloading", "ready"), ["installed"])
        XCTAssertEqual(toast("validating", "failed"), ["failed"])
        XCTAssertEqual(toast("downloading", "validating"), [])
        XCTAssertEqual(toast("missing", "ready"), [])
        XCTAssertEqual(toast("ready", "failed"), [])
    }
}
