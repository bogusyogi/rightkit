#if os(macOS)
import ApplicationServices
import Carbon.HIToolbox
import CoreGraphics
import RightKitAccessibility

/// Takes a plain Command V for itself while wanted, through an event tap that is only up then.
@MainActor
public final class RightKitPasteChordCapture {
    private let onPaste: @MainActor @Sendable () -> Void
    private let onNotice: @Sendable (RightKitEventTapNotice) -> Void
    private var tap: RightKitWatchedEventTap?
    private var token: RightKitEventTapToken?

    public init(onNotice: @escaping @Sendable (RightKitEventTapNotice) -> Void,
                onPaste: @escaping @MainActor @Sendable () -> Void) {
        self.onNotice = onNotice
        self.onPaste = onPaste
    }

    public func setWanted(_ wanted: Bool) {
        if wanted {
            guard tap == nil, RightKitAXTrust.isTrusted() else { return }
            let hub = RightKitWatchedEventTap(location: .cgSessionEventTap, events: [.keyDown], onNotice: onNotice)
            guard hub.start() else { return }
            let paste = onPaste
            token = hub.register(priority: 0) { type, event in
                guard type == .keyDown,
                      event.getIntegerValueField(.keyboardEventKeycode) == Int64(kVK_ANSI_V),
                      event.flags.contains(.maskCommand),
                      event.flags.intersection([.maskShift, .maskAlternate, .maskControl]).isEmpty
                else { return .pass }
                if event.getIntegerValueField(.keyboardEventAutorepeat) == 0 {
                    DispatchQueue.main.async {
                        MainActor.assumeIsolated { paste() }
                    }
                }
                return .swallow
            }
            tap = hub
        } else if let hub = tap {
            if let token { hub.unregister(token) }
            hub.stop()
            tap = nil
            token = nil
        }
    }
}
#endif
