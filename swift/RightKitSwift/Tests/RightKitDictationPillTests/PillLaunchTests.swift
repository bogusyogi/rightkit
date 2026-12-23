#if os(macOS)
import AppKit
import Foundation
import XCTest
@testable import RightKitDictationPill

private final class SplashHostRecord: @unchecked Sendable {
    private let lock = NSLock()
    private var stalledValue = false
    private var actionValues: [Int32] = []

    var stalled: Bool {
        get { lock.withLock { stalledValue } }
        set { lock.withLock { stalledValue = newValue } }
    }

    var actions: [Int32] { lock.withLock { actionValues } }

    func record(_ action: Int32) { lock.withLock { actionValues.append(action) } }
}

@MainActor
final class PillLaunchTests: XCTestCase {
    private let resting = NSSize(width: 64, height: 10)

    func testSplashHandoffClearsAuxiliarySurfaces() {
        let model = PillTestFixture.model()
        model.clipboardVisible = true
        model.singleClipEditing = true
        model.hint = 2

        model.prepareForSplashHandoff()

        XCTAssertFalse(model.clipboardVisible)
        XCTAssertFalse(model.singleClipEditing)
        XCTAssertEqual(model.hint, RightKitPillModel.hiddenHint)
    }

    func testSplashTargetIsCollapsedPillCenteredOnCurrentPanel() {
        let runtime = PillTestFixture.runtime()
        let frame = NSRect(x: 520, y: 4, width: 400, height: 217)

        let target = runtime.splash.collapsedPillTarget(from: frame)

        XCTAssertEqual(target, NSRect(x: 688, y: 4, width: 64, height: 10))
    }

    func testSplashFrameIsCenteredOnSelectedScreen() {
        let screen = NSRect(x: 1440, y: 0, width: 1920, height: 1080)
        let frame = SplashPanelController.centeredFrame(size: NSSize(width: 360, height: 252), in: screen)
        XCTAssertEqual(frame.midX, screen.midX)
        XCTAssertEqual(frame.midY, screen.midY)
    }

    func testSplashContractionRemovesRectangularWindowShadow() {
        let runtime = PillTestFixture.runtime()
        let panel = NSPanel(contentRect: .zero, styleMask: [.borderless], backing: .buffered, defer: false)
        panel.hasShadow = true
        let content = NSView(frame: .zero)
        panel.contentView = content

        runtime.splash.disableContractionShadow(on: panel)

        XCTAssertFalse(panel.hasShadow)
        XCTAssertTrue(content.wantsLayer)
        XCTAssertEqual(content.layer?.cornerRadius, 18)
        XCTAssertTrue(content.layer?.masksToBounds == true)
    }

    func testSplashContractionHidesRenderedContentBeforeMoving() {
        let panel = NSPanel(contentRect: .zero, styleMask: [.borderless], backing: .buffered, defer: false)
        let backdrop = NSView(frame: .zero)
        let renderedContent = NSView(frame: .zero)
        backdrop.addSubview(renderedContent)
        panel.contentView = backdrop

        SplashPanelController.hideContractionContent(on: panel)

        XCTAssertEqual(renderedContent.alphaValue, 0)
    }

    func testSplashWaitsAtLeastThreeSecondsButNeverAddsDelayAfterWarmupRunsLong() {
        let runtime = PillTestFixture.runtime()
        let shownAt = Date(timeIntervalSinceReferenceDate: 100)
        XCTAssertEqual(
            runtime.splash.remainingVisibleDuration(shownAt: shownAt, now: shownAt.addingTimeInterval(0.5)),
            2.5,
            accuracy: 0.001
        )
        XCTAssertEqual(
            runtime.splash.remainingVisibleDuration(shownAt: shownAt, now: shownAt.addingTimeInterval(4)),
            0,
            accuracy: 0.001
        )
    }

    func testSplashHandoffLifecycleKeepsEveryIdleFrameAtFinalGeometryForOneSecond() {
        let handoff = PillLaunchHandoff(restingSize: resting)
        let finalFrame = NSRect(x: 688, y: 4, width: 64, height: 10)

        XCTAssertTrue(handoff.prepare())
        handoff.recordOwnedFrame("prepare-size", frame: finalFrame)
        handoff.recordOwnedFrame("position", frame: finalFrame)
        XCTAssertTrue(handoff.beginContraction())
        handoff.recordOwnedFrame("contraction", frame: finalFrame)
        XCTAssertTrue(handoff.complete())
        handoff.recordHorizon(frame: finalFrame)

        XCTAssertEqual(handoff.phase, .handedOff)
        // Stability applies to the resting window after handoff, not to the arrival before it.
        let afterHandoff = handoff.recorder.frames.drop(while: { $0.event != "handoff" }).dropFirst()
        XCTAssertTrue(afterHandoff.allSatisfy { $0.pillSize == resting })
        XCTAssertEqual(handoff.recorder.frames.map(\.event), ["splash-start", "prepare-size", "position", "contraction-start", "contraction", "handoff", "post-handoff-horizon"])
        XCTAssertEqual(handoff.recorder.frames.last?.elapsedMilliseconds, 1000)
        XCTAssertTrue(handoff.recorder.frames.allSatisfy { $0.pillSize == resting })
    }

    func testSplashHandoffIsIdempotentAndRequiresRealPointerMovementForHover() {
        let handoff = PillLaunchHandoff(restingSize: resting)

        XCTAssertTrue(handoff.prepare())
        XCTAssertFalse(handoff.prepare())
        XCTAssertTrue(handoff.beginContraction())
        XCTAssertFalse(handoff.beginContraction())
        XCTAssertTrue(handoff.complete())
        XCTAssertFalse(handoff.complete())
        XCTAssertFalse(handoff.prepare())
        XCTAssertTrue(handoff.requiresPointerMovement)
        XCTAssertTrue(handoff.acknowledgePointerMovement())
        XCTAssertFalse(handoff.requiresPointerMovement)
        XCTAssertFalse(handoff.acknowledgePointerMovement())
    }

    func testStalledSplashDeadlineForceCompletesHandoffOnce() {
        let handoff = PillLaunchHandoff(restingSize: resting)

        XCTAssertTrue(handoff.prepare())
        XCTAssertTrue(handoff.forceComplete())
        XCTAssertEqual(handoff.phase, .handedOff)
        XCTAssertFalse(handoff.blocksNormalPillMutation)
        XCTAssertFalse(handoff.requiresPointerMovement)
        XCTAssertFalse(handoff.forceComplete())
        XCTAssertEqual(handoff.recorder.frames.map(\.event), ["splash-start", "handoff-forced"])
    }

    func testStaleInitialHoverCannotExpandUntilPointerMovesAfterHandoff() {
        let runtime = PillTestFixture.runtime()
        let controller = PillPanelController(runtime: runtime)
        // The controller holds the runtime unowned; declared first, so released after shutdown.
        defer { withExtendedLifetime(runtime) {} }
        defer { controller.shutdown() }

        // The ledger is driven directly: preparing through the model would order a window front.
        XCTAssertTrue(controller.launchHandoff.prepare())
        XCTAssertEqual(controller.model.presentationCapsuleSize, resting)
        XCTAssertTrue(controller.launchHandoff.beginContraction())
        XCTAssertTrue(controller.launchHandoff.complete())
        controller.model.setHover(true)
        XCTAssertFalse(controller.model.isHovered)
        XCTAssertEqual(controller.model.presentationCapsuleSize, resting)

        XCTAssertTrue(controller.model.acknowledgePointerMovement())
        controller.model.setHover(true)
        XCTAssertTrue(controller.model.isHovered)
    }

    func testDuplicateSplashPreparationIsANoop() {
        let runtime = PillTestFixture.runtime()
        let controller = PillPanelController(runtime: runtime)
        // The controller holds the runtime unowned; declared first, so released after shutdown.
        defer { withExtendedLifetime(runtime) {} }
        defer { controller.shutdown() }

        XCTAssertTrue(controller.launchHandoff.prepare())
        let framesBeforeDuplicate = controller.launchHandoff.recorder.frames

        XCTAssertFalse(controller.model.prepareForSplashHandoff())
        XCTAssertEqual(controller.launchHandoff.phase, .splashPrepared)
        XCTAssertEqual(controller.launchHandoff.recorder.frames, framesBeforeDuplicate)
    }

    func testHubTransitionPreservesHubDestinationFrame() {
        let runtime = PillTestFixture.runtime()
        let transition = HubTransitionController(runtime: runtime)
        let pill = CGRect(x: 650, y: 4, width: 124, height: 44)
        let hub = CGRect(x: 160, y: 30, width: 1120, height: 720)

        let destination = transition.destinationFrame(hub, above: pill)
        XCTAssertEqual(destination.minY, pill.maxY + runtime.configuration.splash.hubPillClearance)
        XCTAssertEqual(destination.width, hub.width)
        XCTAssertEqual(destination.height, hub.height)
    }

    func testHubForwardAndReverseUseTheSameGeometryPath() {
        let pill = CGRect(x: 694, y: 4, width: 52, height: 10)
        let hub = CGRect(x: 160, y: 60, width: 1120, height: 720)
        let forward = HubTransitionController.interpolate(from: pill, to: hub, progress: 0.5)
        let reverse = HubTransitionController.interpolate(from: hub, to: pill, progress: 0.5)

        XCTAssertEqual(forward, reverse)
    }

    func testStallControlsReflectHostStallDecisionAndRouteActions() {
        let record = SplashHostRecord()
        let routed = expectation(description: "action reached the host")
        let callbacks = RightKitPillCallbackQueue(host: PillTestFixture.host(
            splashStalled: { _ in record.stalled },
            splashAction: { action in
                record.record(action)
                routed.fulfill()
            }
        ))

        XCTAssertFalse(callbacks.splashStalled(waitedSecs: 100))
        record.stalled = true
        XCTAssertTrue(callbacks.splashStalled(waitedSecs: 100))

        let model = RightKitSplashModel(
            configuration: PillTestFixture.configuration().splash,
            callbacks: callbacks,
            actionNote: { action in action == RightKitPillStallAction.copy.rawValue ? "Copied" : nil }
        )
        model.perform(action: RightKitPillStallAction.copy.rawValue)
        XCTAssertEqual(model.note, "Copied")
        wait(for: [routed], timeout: 5)
        XCTAssertEqual(record.actions, [RightKitPillStallAction.copy.rawValue])
        XCTAssertEqual([RightKitPillStallAction.retry, .quit, .copy, .reveal].map(\.rawValue), [0, 1, 2, 3])
    }
}
#endif
