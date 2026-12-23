#if os(macOS)
import AppKit

/// Where a pop-up sits under the pointer.
public enum RightKitPointerPlacement {
    /// A square of side `side` centred on `pointer`, kept inside `frame`.
    public static func centred(on pointer: CGPoint, side: CGFloat, within frame: CGRect?) -> CGPoint {
        var origin = CGPoint(x: pointer.x - side / 2, y: pointer.y - side / 2)
        if let frame {
            origin.x = min(max(origin.x, frame.minX), frame.maxX - side)
            origin.y = min(max(origin.y, frame.minY), frame.maxY - side)
        }
        return origin
    }

    /// Centred `gap` below `pointer`, or above it when there is no room, `inset` from the side edges.
    public static func below(_ pointer: CGPoint, size: CGSize, gap: CGFloat, inset: CGFloat,
                             within frame: CGRect?) -> CGPoint {
        var origin = CGPoint(x: pointer.x - size.width / 2, y: pointer.y - size.height - gap)
        if let frame {
            if origin.y < frame.minY { origin.y = pointer.y + gap }
            origin.x = min(max(origin.x, frame.minX + inset), frame.maxX - size.width - inset)
        }
        return origin
    }
}

/// One panel at a time that closes on a click elsewhere, on Escape, or after `idleSeconds`.
@MainActor
public final class RightKitTransientPanel {
    private let idleSeconds: TimeInterval
    private let fadeSeconds: TimeInterval
    private var panel: RightKitOverlayPanel?
    private var fadeOut: (() -> Void)?
    private var globalMonitor: Any?
    private var keyMonitor: Any?
    private var idleTimer: Timer?
    private var fading: RightKitOverlayPanel?
    private var fadeTimer: Timer?

    /// Runs on every close, including one with nothing shown.
    public var onClose: (() -> Void)?

    public init(idleSeconds: TimeInterval, fadeSeconds: TimeInterval) {
        self.idleSeconds = idleSeconds
        self.fadeSeconds = fadeSeconds
    }

    /// Orders `panel` front. `fadeOut` starts the content's closing animation.
    public func present(_ panel: RightKitOverlayPanel, fadeOut: @escaping () -> Void) {
        close(animated: false)
        panel.orderFrontRegardless()
        self.panel = panel
        self.fadeOut = fadeOut

        globalMonitor = NSEvent.addGlobalMonitorForEvents(
            matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown]) { [weak self] _ in
            MainActor.assumeIsolated { self?.close() }
        }
        keyMonitor = NSEvent.addGlobalMonitorForEvents(matching: [.keyDown]) { [weak self] event in
            if event.keyCode == 53 { MainActor.assumeIsolated { self?.close() } }
        }
        restartIdle()
    }

    public func restartIdle() {
        idleTimer?.invalidate()
        idleTimer = Timer.scheduledTimer(withTimeInterval: idleSeconds, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.close() }
        }
    }

    public func close(animated: Bool = true) {
        idleTimer?.invalidate()
        idleTimer = nil
        if let globalMonitor { NSEvent.removeMonitor(globalMonitor) }
        if let keyMonitor { NSEvent.removeMonitor(keyMonitor) }
        globalMonitor = nil
        keyMonitor = nil
        finishFade()
        let closing = panel
        let closingFade = fadeOut
        panel = nil
        fadeOut = nil
        onClose?()
        guard let closing else { return }
        guard animated, let closingFade else {
            closing.orderOut(nil)
            return
        }
        closing.setClickThrough(true)
        closingFade()
        fading = closing
        fadeTimer = Timer.scheduledTimer(withTimeInterval: fadeSeconds, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.finishFade() }
        }
    }

    private func finishFade() {
        fadeTimer?.invalidate()
        fadeTimer = nil
        fading?.orderOut(nil)
        fading = nil
    }
}
#endif
