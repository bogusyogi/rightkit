import XCTest
@testable import RightKitDictationLifecycle

@MainActor
private final class Host {
    var log: [String] = []
    var onboarded = true

    var steps: DictationLaunchSteps {
        DictationLaunchSteps(
            recordDeferred: { self.log.append("deferred") },
            recordStarted: { self.log.append("started") },
            recordReady: { self.log.append("ready") },
            isOnboardingComplete: { self.onboarded },
            recoverInterruptedState: { self.log.append("recover") },
            protectSharedStorage: { self.log.append("protect") },
            consumePendingShare: { self.log.append("share") },
            consumeSharedCommands: { self.log.append("commands") },
            runPendingShortcut: { self.log.append("shortcut") },
            processPendingRecordings: { self.log.append("recordings") },
            configureStore: { self.log.append("store") },
            resolveEntitlement: { self.log.append("resolve") },
            cancelModelWarm: { self.log.append("cancelWarm") },
            retryPendingDeactivation: { self.log.append("deactivation") },
            syncForeground: { self.log.append("sync") }
        )
    }
}

@MainActor
final class DictationLaunchFlowTests: XCTestCase {
    func testPreparationRunsInOrderAndOnce() async {
        let host = Host()
        let flow = DictationLaunchFlow()
        await flow.foregroundTask(isActive: true, steps: host.steps)
        await flow.foregroundTask(isActive: true, steps: host.steps)
        XCTAssertEqual(host.log, [
            "started", "recover", "protect", "share", "commands", "shortcut", "recordings", "ready",
            "store", "resolve",
        ])
    }

    func testBeforeOnboardingNothingQueuedRuns() async {
        let host = Host()
        host.onboarded = false
        let flow = DictationLaunchFlow()
        await flow.foregroundTask(isActive: false, steps: host.steps)
        await flow.foregroundTask(isActive: true, steps: host.steps)
        XCTAssertEqual(host.log, ["deferred", "started", "recover", "protect", "share", "ready", "store", "resolve"])
    }

    func testQueuedWorkRunsCommandsBeforeTheShortcut() async {
        let host = Host()
        await DictationLaunchFlow.runQueuedWork(
            consumeSharedCommands: host.steps.consumeSharedCommands,
            runPendingShortcut: host.steps.runPendingShortcut
        )
        XCTAssertEqual(host.log, ["commands", "shortcut"])
    }

    func testInactiveOnlyRunsQueuedCommands() async {
        let host = Host()
        let flow = DictationLaunchFlow()
        await flow.foregroundTask(isActive: false, steps: host.steps)
        XCTAssertEqual(host.log, ["deferred", "commands", "shortcut"])
        XCTAssertFalse(flow.isPrepared)
    }

    func testSceneChange() async {
        let host = Host()
        let flow = DictationLaunchFlow()
        flow.sceneChanged(isActive: false, steps: host.steps)
        XCTAssertEqual(host.log, ["cancelWarm"])
        host.log = []
        flow.sceneChanged(isActive: true, steps: host.steps)
        while host.log.count < 4 { await Task.yield() }
        XCTAssertEqual(host.log.filter { $0 != "sync" }, ["deactivation", "store", "resolve"])
    }
}
