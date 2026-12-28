#if os(macOS)
import AppKit
import Combine
import SwiftUI
import XCTest
@testable import RightKitDictationPill

@MainActor
final class PillModelTests: XCTestCase {
    func testRecordingFramesOnlyPublishChangedSeconds() {
        let model = PillTestFixture.model()
        model.mode = .recording
        model.recordingStarted = Date.distantFuture
        var updates: [Int] = []
        let subscription = model.$recordingElapsed.dropFirst().sink { updates.append($0) }
        defer { subscription.cancel() }
        for frame in 0..<60 {
            model.integrateLevels(now: Double(frame) / 60)
        }
        XCTAssertTrue(updates.isEmpty)
        model.recordingStarted = Date(timeIntervalSinceNow: -2)
        model.integrateLevels(now: 1)
        XCTAssertEqual(updates.count, 1)
        XCTAssertGreaterThanOrEqual(model.recordingElapsed, 2)
    }

    func testDuplicateRecordingStateDoesNotRestartCapsuleAnimation() {
        XCTAssertTrue(RightKitPillModel.shouldTransitionModePresentation(from: .idle, to: .recording))
        // A refused transition leaves nothing presented; the retry must fire.
        XCTAssertTrue(RightKitPillModel.shouldTransitionModePresentation(from: nil, to: .recording))
        XCTAssertFalse(RightKitPillModel.shouldTransitionModePresentation(from: .recording, to: .recording))
        XCTAssertTrue(RightKitPillModel.shouldTransitionModePresentation(from: .status, to: .status))
    }

    func testVoiceOnlyUpdatesLevel() {
        let model = PillTestFixture.model()
        model.push(.processing, cancellable: true)
        model.push(.level(0.72), cancellable: false)

        XCTAssertEqual(model.mode, .processing)
        XCTAssertEqual(model.level, 0.72, accuracy: 0.0001)
    }

    func testProcessingHasNoAutomaticTimeout() {
        // Every expiry is due at once, so any expiry processing scheduled would run in the drain.
        let model = PillTestFixture.model(timings: PillTestFixture.timings(
            statusDismissDelay: 0, errorDismissDelay: 0, processingIndicatorDelay: 0))
        model.push(.processing, cancellable: true)

        drainMainQueue(after: 0.05)

        XCTAssertEqual(model.mode, .processing)
        XCTAssertTrue(model.cancellable)
    }

    func testProcessingProducesDirectionalWaveLevels() throws {
        try XCTSkipIf(NSWorkspace.shared.accessibilityDisplayShouldReduceMotion, "Reduce Motion flattens the sweep")
        let model = PillTestFixture.model()
        model.mode = .processing

        model.integrateLevels(now: 1.25)

        XCTAssertEqual(model.barLevels.count, 25)
        XCTAssertTrue(model.barLevels.allSatisfy { (0...1).contains($0) })
        XCTAssertGreaterThan(Set(model.barLevels.map { Int($0 * 100) }).count, 1)

        let runtime = PillTestFixture.runtime()
        let controller = PillPanelController(runtime: runtime)
        // The controller holds the runtime unowned; declared first, so released after shutdown.
        defer { withExtendedLifetime(runtime) {} }
        XCTAssertEqual(
            controller.capsuleSize(for: .processing, hovered: false, clipboardVisible: false),
            NSSize(width: 72, height: 32))
    }

    func testIdleTransitionImmediatelyRemovesProcessingWaveform() {
        let model = PillTestFixture.model()
        model.push(.processing, cancellable: true)
        model.integrateLevels(now: 1.25)
        XCTAssertTrue(model.showsProcessingWaveform)
        XCTAssertTrue(model.barLevels.contains(where: { $0 > 0 }))

        model.push(.idle, cancellable: false)

        XCTAssertFalse(model.showsProcessingWaveform)
        XCTAssertTrue(model.barLevels.allSatisfy { $0 == 0 })
    }

    func testCanceledRendersAsCancelledAndErrorRendersItsActionableLabel() {
        let model = PillTestFixture.model()
        model.push(.status(label: "Canceled"), cancellable: false)
        XCTAssertEqual(model.mode, .status)
        XCTAssertEqual(model.statusLabel, "Cancelled")

        model.push(.error(label: "No clear speech"), cancellable: false)
        XCTAssertEqual(model.mode, .error)
        XCTAssertEqual(model.statusLabel, "No clear speech")
        model.shutdown()
    }

    func testClipboardDismissClearsVisibilityAndEditing() {
        let model = PillTestFixture.model()
        model.clipboardVisible = true
        model.singleClipEditing = true

        model.dismissClipboard(notify: false)

        XCTAssertFalse(model.clipboardVisible)
        XCTAssertFalse(model.singleClipEditing)
    }

    func testNativeClipboardPresentationClearsActiveHint() {
        let model = PillTestFixture.model()
        model.hint = 10

        model.setClipboard(
            json: #"[{"delivery_id":"1","transcript":"One"}]"#,
            mode: RightKitPillClipboardMode.recent.rawValue,
            loaded: true
        )

        XCTAssertEqual(model.hint, RightKitPillModel.hiddenHint)
        XCTAssertTrue(model.clipboardVisible)
    }

    func testSingleClipboardPreframesExpandedPillFromProcessingPresentation() {
        let runtime = PillTestFixture.runtime()
        let controller = PillPanelController(runtime: runtime)
        // The controller holds the runtime unowned; declared first, so released after shutdown.
        defer { withExtendedLifetime(runtime) {} }
        defer { controller.shutdown() }
        controller.model.mode = .processing
        controller.model.presentationCapsuleSize = runtime.configuration.geometry.processingSize

        controller.model.setClipboard(
            json: #"[{"delivery_id":"current","transcript":"Testing 1 2 3 4 testing"}]"#,
            mode: RightKitPillClipboardMode.single.rawValue,
            loaded: true
        )

        XCTAssertTrue(controller.model.clipboardVisible)
        XCTAssertEqual(controller.model.presentationCapsuleSize, NSSize(width: 124, height: 44))
    }

    func testVisibilityRestoreClearsHiddenRevealOffset() {
        let model = PillTestFixture.model()

        model.setVisible(false)
        XCTAssertFalse(model.revealProgress)

        model.setVisible(true)

        XCTAssertTrue(model.isVisible)
        XCTAssertTrue(model.revealProgress)
        model.shutdown()
    }

    // MARK: Hover

    private func waitUntilCollapsing(_ model: RightKitPillModel) {
        let collapsing = expectation(description: "hover collapse started")
        let watch = model.$isHoverCollapsing.first(where: { $0 }).sink { _ in collapsing.fulfill() }
        wait(for: [collapsing], timeout: 5)
        watch.cancel()
    }

    private func skipUnderReduceMotion() throws {
        try XCTSkipIf(NSWorkspace.shared.accessibilityDisplayShouldReduceMotion, "Reduce Motion skips the compression")
    }

    func testHoverCollapseUsesDelayThenSlowCompression() throws {
        try skipUnderReduceMotion()
        let model = PillTestFixture.model()
        model.setHover(true)
        model.setHover(false)

        XCTAssertTrue(model.isHovered)
        XCTAssertFalse(model.isHoverCollapsing)
        waitUntilCollapsing(model)
        XCTAssertFalse(model.isHovered)
        XCTAssertTrue(model.isHoverCollapsing)
        drainMainQueue(after: 0.3)
        XCTAssertFalse(model.isHovered)
        XCTAssertFalse(model.isHoverCollapsing)
    }

    func testHoverReentryCancelsCompression() throws {
        try skipUnderReduceMotion()
        let model = PillTestFixture.model()
        model.setHover(true)
        model.setHover(false)
        waitUntilCollapsing(model)
        XCTAssertTrue(model.isHoverCollapsing)

        model.setHover(true)
        drainMainQueue(after: 0.3)

        XCTAssertTrue(model.isHovered)
        XCTAssertFalse(model.isHoverCollapsing)
    }

    /// A hover-exit queued before a mode change must not survive it.
    ///
    /// Recording starts from the pill's play control, with the pointer ON the pill, so a hover-exit
    /// already scheduled collapses the capsule once the mode resize has landed (or starts a resize
    /// that cancels it). The mode change must cancel that queued callback, and must NOT disable
    /// hover-exit for later gestures.
    func testModeChangeCancelsPendingHoverCollapse() throws {
        try skipUnderReduceMotion()
        let model = PillTestFixture.model()
        model.setHover(true)
        model.setHover(false)

        // Inside the hover-exit delay: queued, not started.
        XCTAssertTrue(model.isHovered)
        XCTAssertFalse(model.isHoverCollapsing)

        model.push(.recording, cancellable: false)
        XCTAssertEqual(model.mode, .recording)

        // The queued collapse never runs, so the pointer's hover state stands.
        drainMainQueue(after: 0.3)
        XCTAssertTrue(model.isHovered)
        XCTAssertFalse(model.isHoverCollapsing)

        // A later hover-exit still collapses normally.
        model.setHover(false)
        waitUntilCollapsing(model)
        XCTAssertFalse(model.isHovered)
        XCTAssertTrue(model.isHoverCollapsing)
        model.shutdown()
    }

    private func unshownWindow(hosting host: PillHostingView) -> NSWindow {
        let window = NSWindow(
            contentRect: NSRect(x: 500, y: 100, width: 192, height: 44),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        window.contentView = host
        host.capsuleSize = { NSSize(width: 192, height: 44) }
        return window
    }

    /// The pointer is on an installed pill and then leaves, with the exit still queued.
    private func hoverThenLeave(_ controller: PillPanelController) throws {
        let panel = try XCTUnwrap(controller.panel)
        let host = try XCTUnwrap(panel.contentView as? PillHostingView)
        let on = NSPoint(x: panel.frame.midX, y: panel.frame.minY + 1)
        let off = NSPoint(x: panel.frame.maxX + 500, y: panel.frame.minY + 1)
        host.pointerLocation = { on }
        host.reconcileHover()
        XCTAssertTrue(controller.model.isHovered)
        host.pointerLocation = { off }
        host.reconcileHover()
        XCTAssertTrue(controller.model.isHovered, "the exit is delayed")
    }

    func testAnErrorPushedAsThePointerLeavesClearsHoverAndExpires() throws {
        let runtime = PillTestFixture.runtime(timings: PillTestFixture.timings(errorDismissDelay: 0.05))
        let controller = PillPanelController(runtime: runtime)
        // The controller holds the runtime unowned; declared first, so released after shutdown.
        defer { withExtendedLifetime(runtime) {} }
        controller.install()
        defer { controller.shutdown() }
        try hoverThenLeave(controller)

        controller.model.push(.error(label: nil), cancellable: false)

        XCTAssertFalse(controller.model.isHovered)
        drainMainQueue(after: 0.3)
        XCTAssertEqual(controller.model.mode, .idle)
    }

    func testAHintShownAsThePointerLeavesAnErrorClearsHoverAndExpires() throws {
        let runtime = PillTestFixture.runtime(timings: PillTestFixture.timings(errorDismissDelay: 0.05))
        let controller = PillPanelController(runtime: runtime)
        // The controller holds the runtime unowned; declared first, so released after shutdown.
        defer { withExtendedLifetime(runtime) {} }
        controller.install()
        defer { controller.shutdown() }
        let model = controller.model
        let panel = try XCTUnwrap(controller.panel)
        let host = try XCTUnwrap(panel.contentView as? PillHostingView)
        let on = NSPoint(x: panel.frame.midX, y: panel.frame.minY + 1)
        host.pointerLocation = { on }
        host.reconcileHover()
        model.push(.error(label: nil), cancellable: false)
        drainMainQueue(after: 0.3)
        XCTAssertEqual(model.mode, .error, "a hovered error waits")
        try hoverThenLeave(controller)

        model.setHint(3)

        XCTAssertFalse(model.isHovered)
        drainMainQueue(after: 0.3)
        XCTAssertEqual(model.mode, .idle)
    }

    func testResizeExitKeepsHoverWhenPointerRemainsInsideCenteredCapsule() {
        let host = PillHostingView(rootView: AnyView(EmptyView()))
        let window = unshownWindow(hosting: host)
        defer { host.stopWatching() }
        var hoverEvents: [Bool] = []
        host.onHover = { hoverEvents.append($0) }
        let pointer = NSPoint(x: window.frame.midX + 70, y: window.frame.minY + 22)

        host.reconcileHover(at: pointer)
        host.reconcileHover(at: pointer) // resize-generated exit at same pointer

        XCTAssertEqual(hoverEvents, [true])
    }

    func testHoverWatchdogRunsOnlyWhilePointerIsInsideCapsule() {
        let host = PillHostingView(rootView: AnyView(EmptyView()))
        let window = unshownWindow(hosting: host)
        defer { host.stopWatching() }

        host.reconcileHover(at: NSPoint(x: window.frame.midX, y: window.frame.midY))
        XCTAssertTrue(host.hoverWatchdogActive)
        host.reconcileHover(at: NSPoint(x: window.frame.maxX + 20, y: window.frame.midY))
        XCTAssertFalse(host.hoverWatchdogActive)
    }

    func testHiddenPanelStopsHoverWatchdogAndIgnoresPointer() {
        let host = PillHostingView(rootView: AnyView(EmptyView()))
        let window = unshownWindow(hosting: host)
        defer { host.stopWatching() }
        let inside = NSPoint(x: window.frame.midX, y: window.frame.midY)

        host.reconcileHover(at: inside)
        XCTAssertTrue(host.hoverWatchdogActive)
        host.panelHidden = true
        XCTAssertFalse(host.hoverWatchdogActive)
        host.reconcileHover(at: inside)
        XCTAssertFalse(host.hoverWatchdogActive)
    }

    func testCenteredCapsuleFramePreservesWindowMidpointAndBottomAnchor() {
        let window = NSRect(x: 560, y: 4, width: 320, height: 199)
        let frame = PillHostingView.capsuleFrame(in: window, size: NSSize(width: 124, height: 44))

        XCTAssertEqual(frame.midX, window.midX, accuracy: 0.001)
        XCTAssertEqual(frame.minY, window.minY, accuracy: 0.001)
        XCTAssertEqual(frame.size, NSSize(width: 124, height: 44))
    }

    // MARK: Sizes

    func testPanelContentSizePreservesCollapsedCapsuleAndCapsAuxiliaryContent() {
        let runtime = PillTestFixture.runtime()
        let controller = PillPanelController(runtime: runtime)
        // The controller holds the runtime unowned; declared first, so released after shutdown.
        defer { withExtendedLifetime(runtime) {} }
        defer { controller.shutdown() }

        XCTAssertEqual(controller.fittedContentSize(CGSize(width: 40, height: 8)), NSSize(width: 64, height: 10))
        XCTAssertEqual(controller.fittedContentSize(CGSize(width: 244.2, height: 44.1)), NSSize(width: 245, height: 45))
        XCTAssertEqual(controller.fittedContentSize(CGSize(width: 900, height: 800)), NSSize(width: 640, height: 720))
    }

    func testCapsuleGeometryComesFromModelStateNotAnimatedPreferences() {
        let runtime = PillTestFixture.runtime()
        let controller = PillPanelController(runtime: runtime)
        // The controller holds the runtime unowned; declared first, so released after shutdown.
        defer { withExtendedLifetime(runtime) {} }
        defer { controller.shutdown() }
        controller.model.mode = .recording

        XCTAssertEqual(controller.capsuleSize(), NSSize(width: 106, height: 36))
        controller.model.isHovered = true
        XCTAssertEqual(controller.capsuleSize(), NSSize(width: 189, height: 44))
    }

    /// The panel is built but never ordered front: the model stays invisible.
    func testInstalledPanelKeepsCollapsedFrame() {
        let runtime = PillTestFixture.runtime()
        let controller = PillPanelController(runtime: runtime)
        // The controller holds the runtime unowned; declared first, so released after shutdown.
        defer { withExtendedLifetime(runtime) {} }
        controller.install()
        defer { controller.shutdown() }

        drainMainQueue(after: 0.2)

        XCTAssertEqual(controller.panel?.frame.size, NSSize(width: 64, height: 10))
        XCTAssertEqual(controller.panel?.hasShadow, false)
    }

    // MARK: Hints

    func testHintNeverCollapsesOrFreezesTheCapsuleOfALiveMode() {
        let runtime = PillTestFixture.runtime()
        let controller = PillPanelController(runtime: runtime)
        // The controller holds the runtime unowned; declared first, so released after shutdown.
        defer { withExtendedLifetime(runtime) {} }
        defer { controller.shutdown() }
        let model = controller.model
        model.mode = .recording
        model.presentationCapsuleSize = controller.capsuleSize()
        controller.prepareHintPresentation()
        XCTAssertEqual(model.presentationCapsuleSize, NSSize(width: 106, height: 36),
            "showing a hint while recording must keep the recording capsule")
        model.hint = 3
        model.mode = .processing
        XCTAssertTrue(controller.transitionModePresentation(), "a visible hint must not refuse a mode transition")
        model.mode = .idle
        controller.prepareHintPresentation()
        XCTAssertEqual(model.presentationCapsuleSize, NSSize(width: 64, height: 10))
    }

    func testHintCompactsIdleHoverButPreservesRecordingHoverControls() {
        let runtime = PillTestFixture.runtime()
        let controller = PillPanelController(runtime: runtime)
        // The controller holds the runtime unowned; declared first, so released after shutdown.
        defer { withExtendedLifetime(runtime) {} }
        defer { controller.shutdown() }
        let model = controller.model

        model.mode = .idle
        model.isHovered = true
        model.presentationCapsuleSize = controller.capsuleSize()
        model.setHint(3)
        XCTAssertFalse(model.isHovered)
        XCTAssertEqual(model.presentationCapsuleSize, NSSize(width: 64, height: 10))

        model.setHint(RightKitPillModel.hiddenHint)
        XCTAssertEqual(
            model.presentationCapsuleSize,
            controller.capsuleSize(),
            "idle compact geometry remains after hint dismissal"
        )

        model.mode = .recording
        model.isHovered = true
        model.presentationCapsuleSize = controller.capsuleSize()
        model.setHint(3)
        XCTAssertTrue(model.isHovered)
        XCTAssertEqual(model.presentationCapsuleSize, NSSize(width: 189, height: 44))
    }

    func testAClosingHintAndCardStayMountedForTheirExit() {
        let model = PillTestFixture.model()
        XCTAssertEqual(model.mountedHint, RightKitPillModel.hiddenHint)
        XCTAssertFalse(model.clipboardMounted)
        model.retiringHint = 3
        XCTAssertEqual(model.mountedHint, 3)
        model.hint = 4
        XCTAssertEqual(model.mountedHint, 4)
        model.clipboardRetiring = true
        XCTAssertTrue(model.clipboardMounted)
    }

    func testDismissHintHidesTheHint() {
        let model = PillTestFixture.model()
        model.setHint(3)
        model.dismissHint()
        XCTAssertEqual(model.hint, RightKitPillModel.hiddenHint)
    }
}
#endif
