import Foundation

/// The app's recorder as intents, controls and Live Activities drive it.
@MainActor
public protocol SystemSurfaceRecorder: AnyObject {
    var isRecording: Bool { get }
    func startFromSystemSurface(source: String) async throws
    func stopAndCopyFromSystemSurface(source: String) async throws -> String
    func cancelFromSystemSurface(source: String) async throws
    func toggle(source: String) async throws
}

/// The in-process recording driver over the app's recorder. A start that came back to the
/// foreground waits for the app to be active first.
@MainActor
public final class SystemSurfaceRecordingDriver: RightKitRecordingDriver {
    public let processHandle = RightKitRecordingBridge.currentProcessHandle
    private let recorder: any SystemSurfaceRecorder
    private let isAppActive: @MainActor () -> Bool
    private let didBecomeActive: Notification.Name
    private let trace: @MainActor (String, [String: Any]) -> Void
    private let launchTrace: @MainActor (String, [String: Any]) -> Void

    public init(
        recorder: any SystemSurfaceRecorder,
        isAppActive: @escaping @MainActor () -> Bool,
        didBecomeActive: Notification.Name,
        trace: @escaping @MainActor (String, [String: Any]) -> Void,
        launchTrace: @escaping @MainActor (String, [String: Any]) -> Void
    ) {
        self.recorder = recorder
        self.isAppActive = isAppActive
        self.didBecomeActive = didBecomeActive
        self.trace = trace
        self.launchTrace = launchTrace
    }

    public var isRecording: Bool { recorder.isRecording }

    public func start(source: String) async throws {
        launchTrace("intent_dispatch_start_entered", ["source": source])
        if let waitedMs = await RecordingIntentActions.waitForForeground(
            source: source,
            isAppActive: isAppActive,
            didBecomeActive: didBecomeActive
        ) {
            trace("record_foreground_continuation_start", [
                "source": source,
                "app_active": isAppActive(),
                "waited_for_active_ms": waitedMs,
            ])
        }
        try await recorder.startFromSystemSurface(source: source)
    }

    public func stopAndCopy(source: String) async throws -> String {
        try await recorder.stopAndCopyFromSystemSurface(source: source)
    }

    public func cancel(source: String) async throws {
        try await recorder.cancelFromSystemSurface(source: source)
    }

    public func toggle(source: String) async throws {
        try await recorder.toggle(source: source)
    }
}
