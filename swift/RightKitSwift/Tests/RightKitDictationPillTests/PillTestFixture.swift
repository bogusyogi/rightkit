#if os(macOS)
import AppKit
import Foundation
import SwiftUI
import XCTest
@testable import RightKitDictationPill

/// A host with neutral values. Nothing here puts a window on screen.
enum PillTestFixture {
    static func configuration(timings: RightKitPillTimings = timings()) -> RightKitPillConfiguration {
        RightKitPillConfiguration(
            geometry: RightKitPillGeometry(
                restingSize: CGSize(width: 64, height: 10),
                initialCapsuleSize: CGSize(width: 64, height: 10),
                idleExpandedSize: CGSize(width: 124, height: 44),
                recordingCompactSize: CGSize(width: 106, height: 36),
                recordingExpandedSize: CGSize(width: 189, height: 44),
                processingSize: CGSize(width: 72, height: 32),
                statusFallbackSize: CGSize(width: 82, height: 32),
                launchExpandedSize: CGSize(width: 150, height: 44),
                clipboardCapsuleSize: CGSize(width: 124, height: 44),
                recentClipboardSize: CGSize(width: 320, height: 200),
                recentClipboardWrappedRowHeight: 24,
                recentClipboardWrapCharacterCount: 40,
                recentClipboardLimit: 3,
                maxContentWidth: 640,
                maxContentHeight: 720,
                bottomInset: 4
            ),
            timings: timings,
            labels: RightKitPillLabels(
                done: "Done", saved: "Saved", cancelled: "Cancelled", error: "Error",
                cancelledAliases: ["canceled", "cancelled"]
            ),
            windows: RightKitPillWindows(
                pillLevel: .statusBar, pillCollectionBehavior: [.canJoinAllSpaces],
                hubTransitionLevel: .floating, hubTransitionCollectionBehavior: [],
                splashLevel: .floating, splashCollectionBehavior: []
            ),
            splash: RightKitPillSplashConfiguration(
                size: CGSize(width: 360, height: 252), initialMessage: "Starting", progressMessages: [],
                stepCount: 4, tickInterval: 0.25, minimumVisibleDuration: 3, contractionDuration: 0.9,
                contractionWatchdogSlack: 0.5, handoffDeadline: 5, stallPollInterval: 1,
                contractionTimingControlPoints: [0, 0, 1, 1], hubExpansionDuration: 0.3, hubPillClearance: 8
            ),
            barCount: 25,
            clipboardLinkedHint: nil,
            closeSingleClipboardAfterCopy: true,
            closeRecentClipboardAfterCopy: false,
            clipboardCopiedMarkDuration: 1,
            clipboardFailedMarkDuration: 1,
            clipboardCloseAfterCopyDelay: 0.2
        )
    }

    static func timings(
        statusDismissDelay: Double = 60, errorDismissDelay: Double = 60, processingIndicatorDelay: Double = 60
    ) -> RightKitPillTimings {
        RightKitPillTimings(
            statusDismissDelay: statusDismissDelay, errorDismissDelay: errorDismissDelay, hideOrderOutDelay: 0.2,
            hoverExitDelay: 0.1, hoverExitFallbackDuration: 0.2, cardRetireDelay: 0.2,
            processingIndicatorDelay: processingIndicatorDelay, copyLastCopiedHold: 1, copyLastEmptyHold: 1,
            copyLastFailedHold: 1, introDuration: 1, capsuleResponse: 0.18, capsuleDamping: 1,
            hoverWatchdogInterval: 0.05
        )
    }

    static func host(
        splashStalled: @escaping @Sendable (Int32) -> Bool = { _ in false },
        splashAction: @escaping @Sendable (Int32) -> Void = { _ in }
    ) -> RightKitPillHost {
        RightKitPillHost(
            copyText: { _ in true },
            updateHistoryItem: { _, _ in },
            openHub: { _ in },
            dismissHint: {},
            setScreenshotDestination: { _ in },
            log: { _, _ in },
            stopRecording: {},
            cancelProcessing: {},
            startDictation: {},
            stopAndSend: {},
            requestClipboardItems: {},
            recoverTerminalError: { _ in },
            terminalErrorGeneration: { -1 },
            splashStalled: splashStalled,
            splashAction: splashAction,
            copyLast: { .empty }
        )
    }

    static let barTunings = RightKitPillBarTunings(
        levelFloor: 0.1, levelRange: 0.9, levelExponent: 0.7,
        envelopeBase: 0.3, envelopeGain: 0.7, envelopeExponent: 0.7,
        flutterRateBase: 8, flutterRateStep: 0.6, flutterRateMod: 5,
        flutterPhaseStep: 1.4, flutterDepth: 0.2,
        slotFloor: 0.08, riseK: 0.5, fallK: 0.2,
        breathPeriodMin: 2, breathPeriodMax: 4, breathPeriodMul: 7, breathPeriodMod: 5,
        breathPhaseStep: 0.9, breathAmplitude: 0.05, breathFadeLevel: 0.06,
        sweepRate: 5, sweepPhaseStep: 0.5, sweepFloor: 0.2, sweepGain: 0.8,
        sweepExponent: 2.8, reducedMotionSweepHeight: 0.3
    )

    @MainActor
    static func views() -> RightKitPillViews {
        let tunings = barTunings
        return RightKitPillViews(
            makeRoot: { _, _ in AnyView(EmptyView()) },
            registerResources: {},
            warmContent: {},
            statusCapsuleSize: { _ in CGSize(width: 90, height: 32) },
            makeSplashRoot: { _ in AnyView(EmptyView()) },
            warmSplash: {},
            splashBackdrop: { (cornerRadius: 18, color: .black) },
            splashActionNote: { action in action == RightKitPillStallAction.copy.rawValue ? "Copied" : nil },
            makeHubShell: { _ in AnyView(EmptyView()) },
            hubShellFallbackColor: { .black },
            hubEasing: { $0 },
            hideAnimation: .linear(duration: 0.1),
            revealAnimation: .linear(duration: 0.1),
            introIntensity: { _ in 0 },
            introBloomStarted: nil,
            barLevels: { mode, level, now, previous, reduceMotion in
                tunings.levels(mode: mode, level: level, now: now, previous: previous, reduceMotion: reduceMotion)
            }
        )
    }

    /// A model with no panel controller.
    @MainActor
    static func model(timings: RightKitPillTimings = timings()) -> RightKitPillModel {
        RightKitPillModel(
            configuration: configuration(timings: timings).validated(),
            callbacks: RightKitPillCallbackQueue(host: host()),
            views: views(),
            sounds: nil
        )
    }

    /// Keep the returned runtime alive for as long as a controller built on it: the reference is unowned.
    @MainActor
    static func runtime(timings: RightKitPillTimings = timings()) -> RightKitPillRuntime {
        RightKitPillRuntime(
            configuration: configuration(timings: timings),
            views: views(),
            callbacks: RightKitPillCallbackQueue(host: host()),
            sounds: nil
        )
    }
}

extension XCTestCase {
    /// Runs the main queue past `seconds`. Work queued there with an earlier deadline has run on return.
    @MainActor
    func drainMainQueue(after seconds: TimeInterval) {
        let drained = expectation(description: "main queue drained")
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { drained.fulfill() }
        wait(for: [drained], timeout: 5)
    }
}
#endif
