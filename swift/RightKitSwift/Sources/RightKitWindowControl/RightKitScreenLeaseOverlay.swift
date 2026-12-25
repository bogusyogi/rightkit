#if os(macOS)
import AppKit
import RightKitEngineClient
import RightKitOverlay
import RightKitSystem

/// Shows that an agent is about to take the screen or has it, from the engine's screen lease, and
/// gives the owner a way to end it.
@MainActor
public final class RightKitScreenLeaseOverlay {
    public enum Stage: Equatable, Sendable {
        case none
        case warning(app: String, seconds: Int)
        case held(app: String, seconds: Int)

        init(_ object: [String: Any]) {
            guard object["active"] as? Bool == true else { self = .none; return }
            let app = object["app"] as? String ?? ""
            let seconds = (object["secondsLeft"] as? NSNumber)?.intValue ?? 0
            switch object["state"] as? String {
            case "warning": self = .warning(app: app, seconds: seconds)
            case "held": self = .held(app: app, seconds: seconds)
            default: self = .none
            }
        }
    }

    private let engine: HostEngineLink
    private let enabled: @MainActor () -> Bool
    private let words: @MainActor (Stage) -> (text: String, action: String)
    private let overlay: RightKitTakeoverOverlay
    private let loop: RightKitPollLoop
    private var shown: Stage = .none
    private let silenceLimit: TimeInterval
    /// When the engine last answered, on the uptime clock.
    private var heard: TimeInterval = 0

    public init(
        engine: HostEngineLink, interval: TimeInterval, tint: NSColor, enabled: @escaping @MainActor () -> Bool,
        words: @escaping @MainActor (Stage) -> (text: String, action: String)
    ) {
        self.engine = engine
        self.enabled = enabled
        self.words = words
        overlay = RightKitTakeoverOverlay(tint: tint)
        silenceLimit = max(5, interval * 3)
        loop = RightKitPollLoop(every: interval, tolerance: interval / 5)
    }

    public func start() {
        loop.start { [weak self] in self?.probe() }
    }

    public func stop() {
        loop.stop()
        if shown != .none { end() }
        hide()
    }

    private func probe() {
        guard enabled() else {
            if shown != .none { hide() }
            return
        }
        // The overlay does not outlive its engine: gone, failing or hung, it comes down.
        if shown != .none, ProcessInfo.processInfo.systemUptime - heard > silenceLimit { hide() }
        guard engine.isAvailable else { return }
        loop.run { [weak self] in
            guard let object = await self?.engine.reply("screen.lease.current") else { return }
            // A reply that lands after stop() must not put the overlay back.
            guard let self, self.loop.isRunning else { return }
            self.heard = ProcessInfo.processInfo.systemUptime
            self.apply(Stage(object))
        }
    }

    private func end() {
        Task { [engine] in _ = await engine.value("screen.lease.end") }
    }

    private func apply(_ stage: Stage) {
        guard stage != shown else { return }
        shown = stage
        guard stage != .none else {
            hide()
            return
        }
        let line = words(stage)
        overlay.showPill(text: line.text, action: line.action, onPress: { [weak self] in self?.end() })
        if case .warning = stage {
            overlay.hideBorders()
            overlay.watchEscape { [weak self] in self?.end() }
        } else {
            overlay.showBorders()
            overlay.watchEscape(nil)
        }
    }

    private func hide() {
        shown = .none
        overlay.hide()
    }
}
#endif
