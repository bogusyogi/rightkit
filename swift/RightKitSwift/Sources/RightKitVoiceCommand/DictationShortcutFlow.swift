import Foundation
import RightKitStore

/// The app-side state a shortcut or deep-link action acts on.
@MainActor
public protocol DictationShortcutHost: AnyObject {
    associatedtype ShortcutAction: Sendable

    var isRecording: Bool { get }
    var status: String { get set }
    var onboardingFinished: Bool { get }
    func kind(of action: ShortcutAction) -> DictationShortcutKind
    /// The name written to telemetry.
    func name(of action: ShortcutAction) -> String
    func savePendingShortcut(_ action: ShortcutAction)
    func takePendingShortcut() -> ShortcutAction?
    func traceShortcut(_ event: String, _ fields: [String: Any])
    func toggleRecording() async
    func startRecording() async
    func stopRecordingFromShortcut() async
    func cancelRecording() async
    func copyLatestTranscript()
}

@MainActor
public enum DictationShortcutFlow {
    /// Holds recording actions until onboarding is done; copying needs no setup.
    public static func handle<H: DictationShortcutHost>(
        _ host: H, _ action: H.ShortcutAction, noActiveRecordingStatus: String
    ) async {
        host.traceShortcut("shortcut_received", [
            "action": host.name(of: action),
            "onboarding_complete": host.onboardingFinished,
        ])
        if !host.onboardingFinished, host.kind(of: action) != .copyLatest {
            host.savePendingShortcut(action)
            host.traceShortcut("shortcut_queued_for_onboarding", ["action": host.name(of: action)])
            return
        }
        await run(host, action, noActiveRecordingStatus: noActiveRecordingStatus)
    }

    /// `action` reads the app's routes; a URL that is none of them is ignored.
    public static func handleDeepLink<H: DictationShortcutHost>(
        _ host: H, _ url: URL, action: (URL) -> H.ShortcutAction?, noActiveRecordingStatus: String
    ) async {
        guard let action = action(url) else { return }
        host.traceShortcut("deep_link_received", [
            "action": host.name(of: action),
            "route": url.host ?? url.path,
        ])
        await handle(host, action, noActiveRecordingStatus: noActiveRecordingStatus)
    }

    public static func consumePending<H: DictationShortcutHost>(
        _ host: H, noActiveRecordingStatus: String
    ) async {
        guard let action = host.takePendingShortcut() else { return }
        host.traceShortcut("shortcut_pending_consumed", ["action": host.name(of: action)])
        await run(host, action, noActiveRecordingStatus: noActiveRecordingStatus)
    }

    /// Handles a pending action that needs no suspension, so it can run inside a URL or
    /// activation callback. Anything else is put back.
    public static func consumePendingIfSynchronous<H: DictationShortcutHost>(
        _ host: H, reason: String, noActiveRecordingStatus: String
    ) -> Bool {
        guard let action = host.takePendingShortcut() else { return false }
        func traceConsumed() {
            host.traceShortcut("shortcut_pending_consumed_sync", [
                "action": host.name(of: action),
                "reason": reason,
            ])
        }
        switch host.kind(of: action) {
        case .copyLatest:
            traceConsumed()
            host.copyLatestTranscript()
            return true
        case .stopAndCopy where !host.isRecording:
            traceConsumed()
            host.copyLatestTranscript()
            return true
        case .stop where !host.isRecording:
            traceConsumed()
            host.status = noActiveRecordingStatus
            return true
        default:
            host.savePendingShortcut(action)
            return false
        }
    }

    #if DEBUG
    /// A test launch's queued shortcut, after the launch state is seeded. With setup done, an action that
    /// needs no suspension runs now; a launch that completed setup itself also consumes the queue.
    public static func consumeAtTestLaunch<H: DictationShortcutHost>(
        _ host: H, reason: String, completedByLaunch: Bool, noActiveRecordingStatus: String
    ) {
        if host.onboardingFinished {
            _ = consumePendingIfSynchronous(host, reason: reason, noActiveRecordingStatus: noActiveRecordingStatus)
        }
        if completedByLaunch {
            Task { [weak host] in
                guard let host else { return }
                await DictationShortcutFlow.consumePending(host, noActiveRecordingStatus: noActiveRecordingStatus)
            }
        }
    }
    #endif

    public static func run<H: DictationShortcutHost>(
        _ host: H, _ action: H.ShortcutAction, noActiveRecordingStatus: String
    ) async {
        host.traceShortcut("shortcut_running", ["action": host.name(of: action)])
        switch host.kind(of: action) {
        case .toggle:
            await host.toggleRecording()
        case .start:
            if !host.isRecording {
                await host.startRecording()
            }
        case .stop:
            if host.isRecording {
                await host.stopRecordingFromShortcut()
            } else {
                host.status = noActiveRecordingStatus
            }
        case .stopAndCopy:
            if host.isRecording {
                await host.stopRecordingFromShortcut()
            } else {
                host.copyLatestTranscript()
            }
        case .cancel:
            await host.cancelRecording()
        case .copyLatest:
            host.copyLatestTranscript()
        case .openApp:
            break
        }
    }
}
