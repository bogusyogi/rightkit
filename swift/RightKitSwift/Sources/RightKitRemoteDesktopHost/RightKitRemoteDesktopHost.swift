#if os(macOS)
import CoreGraphics
import RightKitSystem

/// Shares one chosen display of the logged-in console session as H.264 and takes input for it.
///
/// Nothing captures or encodes until `start`, and `stop` frees both. Control is off after every start.
/// There is no audio, clipboard or recording. Events arrive in order on a private queue: the handler
/// must return quickly and must not wait on this host.
public actor RightKitRemoteDesktopHost {
    public struct Permissions: Sendable, Equatable {
        public let screenRecording: RightKitPermissionStatus
        public let accessibility: RightKitPermissionStatus
    }

    private let onEvent: @Sendable (RightKitRemoteDesktopEvent) -> Void
    private var capture: RightKitRemoteDesktopCapture?

    public init(onEvent: @escaping @Sendable (RightKitRemoteDesktopEvent) -> Void) {
        self.onEvent = onEvent
    }

    deinit { capture?.shutdown() }

    /// Never prompts. `RightKitPermissionProbes` has the system prompts and the settings panes.
    public static func permissions() -> Permissions {
        Permissions(
            screenRecording: RightKitPermissionProbes.screenRecording(),
            accessibility: RightKitPermissionProbes.accessibility())
    }

    /// The ids that `RightKitRemoteDesktopConfiguration.displayID` can name.
    public static func activeDisplayIDs() -> [UInt32] {
        var ids = [CGDirectDisplayID](repeating: 0, count: 16)
        var count: UInt32 = 0
        guard CGGetActiveDisplayList(UInt32(ids.count), &ids, &count) == .success else { return [] }
        return Array(ids.prefix(Int(count)))
    }

    /// Ends any earlier run first. A run that was stopped by an error is replaced only by another `start`.
    public func start(_ configuration: RightKitRemoteDesktopConfiguration) async throws {
        await stop()
        let next = RightKitRemoteDesktopCapture(configuration: configuration, onEvent: onEvent)
        capture = next
        do {
            try await next.start()
        } catch {
            await next.stop()
            if capture === next { capture = nil }
            throw error
        }
    }

    /// Releases held keys and buttons, then stops capture and encoder.
    public func stop() async {
        guard let running = capture else { return }
        capture = nil
        await running.stop()
    }

    /// Returns whether control is now on; it stays off without the Accessibility grant.
    @discardableResult
    public func setControlEnabled(_ enabled: Bool) -> Bool {
        capture?.setControlEnabled(enabled) ?? false
    }

    /// Returns false, posting nothing, when control is off, the screen is locked or `geometryEpoch`
    /// is not the current one.
    @discardableResult
    public func inject(_ input: RightKitRemoteDesktopInput, geometryEpoch: UInt32) -> Bool {
        capture?.inject(input, geometryEpoch: geometryEpoch) ?? false
    }

    public func requestKeyframe() {
        capture?.requestKeyframe()
    }

    public func setBitrate(_ bitsPerSecond: Int) {
        capture?.setBitrate(bitsPerSecond)
    }
}
#endif
