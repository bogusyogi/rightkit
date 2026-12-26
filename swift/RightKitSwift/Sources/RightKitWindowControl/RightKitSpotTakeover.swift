#if os(macOS)
import AppKit
import RightKitAccessibility
import RightKitEngineClient
import RightKitOverlay
import RightKitSystem

/// Hands one place on the screen to the owner while an agent waits: finds the place, dims the rest
/// and puts the host's card beside it.
@MainActor
public final class RightKitSpotTakeover {
    public struct Spot: Equatable, Sendable {
        /// Where the rectangle came from: the engine, or else the focused element, the front window or
        /// the whole screen.
        public enum Source: Sendable { case region, focusedElement, frontWindow, fullScreen }

        let id: String
        public let label: String
        public let app: String
        public let window: String
        let rect: CGRect
        public let secondsLeft: Int?
        public let source: Source

        /// The countdown alone does not make another spot.
        public static func == (a: Spot, b: Spot) -> Bool {
            a.id == b.id && a.label == b.label && a.app == b.app && a.window == b.window && a.rect == b.rect && a.source == b.source
        }
    }

    private let engine: HostEngineLink
    private let interval: TimeInterval
    private let followInterval: TimeInterval
    private let cardSize: NSSize
    private let card: @MainActor (Spot, Bool) -> NSView
    private let countdown: @MainActor (Int?) -> Void
    private let overlay: RightKitSpotlightOverlay
    private let loop: RightKitPollLoop
    private var showAll = false
    private var shown: Spot?
    private var answered: String?
    /// When the engine last answered, on the uptime clock.
    private var heard: TimeInterval = 0

    /// - Parameters:
    ///   - followInterval: the beat while a spot is up; `interval` otherwise.
    ///   - card: the card of a spot; true while the owner chose to see the whole screen.
    ///   - countdown: the seconds left, on every read while the card is up.
    public init(
        engine: HostEngineLink, interval: TimeInterval, followInterval: TimeInterval, dim: NSColor, edge: NSColor,
        cardSize: NSSize, card: @escaping @MainActor (Spot, Bool) -> NSView,
        countdown: @escaping @MainActor (Int?) -> Void
    ) {
        self.engine = engine
        self.interval = interval
        self.followInterval = followInterval
        self.cardSize = cardSize
        self.card = card
        self.countdown = countdown
        overlay = RightKitSpotlightOverlay(dim: dim, edge: edge)
        loop = RightKitPollLoop(every: interval, tolerance: interval * 0.3)
        // Escape takes the agent off the step, as the card's cancel does.
        overlay.onEscape = { [weak self] in self?.answer(done: false) }
        overlay.onScreensChange = { [weak self] in
            if let self, let spot = self.shown { self.show(spot) }
        }
    }

    public func start() {
        loop.start { [weak self] in self?.probe() }
    }

    public func stop() {
        loop.stop()
        if let spot = shown { end(spot.id, outcome: "cancelled") }
        hide()
    }

    private func probe() {
        // A takeover does not outlive its engine: gone, failing or hung, the overlay comes down.
        if shown != nil, ProcessInfo.processInfo.systemUptime - heard > max(5, followInterval * 3) { hide() }
        guard engine.isAvailable else { return }
        loop.run { [weak self] in
            guard let object = await self?.engine.reply("screen.spot.current") else { return }
            // A reply that lands after stop() must not put the overlay back.
            guard let self, self.loop.isRunning else { return }
            self.heard = ProcessInfo.processInfo.systemUptime
            self.apply(Self.spot(object))
        }
    }

    private static func spot(_ object: [String: Any]) -> Spot? {
        guard object["active"] as? Bool == true, let id = object["id"] as? String else { return nil }
        var rect = CGRect.zero
        if let list = object["region"] as? [NSNumber], list.count == 4 {
            rect = CGRect(x: list[0].doubleValue, y: list[1].doubleValue, width: list[2].doubleValue, height: list[3].doubleValue)
        } else {
            let box = (object["region"] as? [String: Any]) ?? object
            func number(_ key: String) -> CGFloat { CGFloat((box[key] as? NSNumber)?.doubleValue ?? 0) }
            rect = CGRect(x: number("x"), y: number("y"), width: number("w"), height: number("h"))
        }
        var source = Spot.Source.region
        var app = object["app"] as? String ?? ""
        var window = ""
        if let target = object["targetWindow"] as? [String: Any] {
            window = target["window"] as? String ?? target["title"] as? String ?? ""
            if app.isEmpty { app = target["app"] as? String ?? "" }
        } else if let target = object["targetWindow"] as? String {
            window = target
        }
        if rect.width < 1 || rect.height < 1 {
            if let front = RightKitOverlayFullScreen.frontWindow(ofAppNamed: app) {
                if let element = RightKitAXElement.focusedRect(pid: front.pid, within: front.rect) {
                    rect = element
                    source = .focusedElement
                } else {
                    rect = front.rect
                    source = .frontWindow
                }
            } else {
                rect = CGRect(origin: .zero, size: NSScreen.screens.first?.frame.size ?? .zero)
                source = .fullScreen
                guard rect.width >= 1, rect.height >= 1 else { return nil }
            }
        }
        var left = (object["secondsLeft"] as? NSNumber)?.intValue
        if left == nil, let expires = (object["expires"] as? NSNumber)?.doubleValue {
            left = max(0, Int(expires - Date().timeIntervalSince1970))
        }
        return Spot(id: id, label: object["label"] as? String ?? "", app: app, window: window, rect: rect, secondsLeft: left, source: source)
    }

    private func end(_ id: String, outcome: String) {
        Task { [engine] in _ = await engine.value("screen.spot.end", ["id": id, "outcome": outcome]) }
    }

    private func apply(_ spot: Spot?) {
        guard let spot else {
            answered = nil
            showAll = false
            hide()
            return
        }
        guard spot.id != answered else { return }
        if spot != shown { show(spot) }
        countdown(spot.secondsLeft)
    }

    private func show(_ spot: Spot) {
        hide()
        let dimming = !showAll && spot.source != .fullScreen
        guard overlay.show(rect: spot.rect, dimming: dimming, card: card(spot, showAll), cardSize: cardSize) else { return }
        shown = spot
        loop.setInterval(followInterval, tolerance: followInterval * 0.3)
    }

    private func hide() {
        overlay.hide()
        shown = nil
        loop.setInterval(interval, tolerance: interval * 0.3)
    }

    /// Switches between the dimmed spot and the whole screen.
    public func toggleShowAll() {
        guard let spot = shown else { return }
        showAll.toggle()
        show(spot)
    }

    /// Ends the hand-over: the owner did the step, or took the agent off it.
    public func answer(done: Bool) {
        guard let spot = shown else { return }
        answered = spot.id
        showAll = false
        hide()
        end(spot.id, outcome: done ? "done" : "cancelled")
    }
}
#endif
