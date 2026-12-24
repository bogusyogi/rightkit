#if os(macOS)
import AppKit

/// A damped spring stepped twice a frame.
public struct RightKitBorderSpring: Sendable {
    public var response: CGFloat
    public var damping: CGFloat

    public init(response: CGFloat, damping: CGFloat) {
        self.response = response
        self.damping = damping
    }

    public func step(gap: CGFloat, velocity: CGFloat, elapsed: CGFloat) -> (moved: CGFloat, velocity: CGFloat) {
        let omega = 2 * .pi / response
        var moved: CGFloat = 0, velocity = velocity
        for _ in 0..<2 {
            let dt = elapsed / 2
            let acceleration = omega * omega * (gap - moved) - 2 * damping * omega * velocity
            velocity += acceleration * dt
            moved += velocity * dt
        }
        return (moved, velocity)
    }
}

/// The surface a ``RightKitBorderDrag`` carries round a display's border.
@MainActor
public protocol RightKitBorderDragHost: AnyObject {
    var borderScreen: NSScreen? { get }
    var borderEdge: RightKitScreenEdge { get }
    /// The panel's frame and, from the panel's start along the edge, the middle of what is held; nil
    /// with no panel.
    var borderGrab: (panel: NSRect, middle: CGFloat)? { get }
    /// How long the surface is drawn on `edge`.
    func borderLength(on edge: RightKitScreenEdge) -> CGFloat
    /// What it keeps clear past its far end.
    var borderTrailingRoom: CGFloat { get }
    /// Whether it rests at `position` as it is, drawn by its own panel.
    func borderKeeps(_ position: CGFloat, on track: RightKitBorderTrack) -> Bool

    /// A drag began. Close what is open; the surface is read after this.
    func borderDragBegan()
    /// Make ready what draws the surface while it travels.
    func borderDragPrepare(on screen: NSScreen)
    func borderDragReleased()
    /// Draws the travelling surface and answers the corner it lies round, if any.
    func borderDraw(at position: CGFloat, velocity: CGFloat, on screen: NSScreen) -> RightKitBorderTrack.Bend?
    /// Moves the panel to `position`.
    func borderPut(at position: CGFloat, on screen: NSScreen)
    /// Gives the drawing back to the panel at `position`, if something else draws it.
    func borderUncover(at position: CGFloat, on screen: NSScreen)
    /// The drag has stopped following the pointer.
    func borderDragLanding()
    /// It ended on another edge than it began on.
    func borderDragMovedEdge()
    /// The last step of a drag.
    func borderDragEnded()
    /// The landing has had its time and no other drag began since.
    func borderDragRested()
}

/// Carries a surface round a display's border: it follows the pointer on a spring, and on release
/// settles clear of corners and within its edge.
@MainActor
public final class RightKitBorderDrag {
    public weak var host: (any RightKitBorderDragHost)?
    public private(set) var isDragging = false
    public private(set) var isSettling = false

    private var pointer: RightKitBorderPointer
    private let follow: RightKitBorderSpring
    private let settle: RightKitBorderSpring
    private let rests: TimeInterval
    private var target: CGFloat?
    private var shown: CGFloat?
    private var velocity: CGFloat = 0
    private var link: CADisplayLink?
    private var ticker: RightKitDisplayTick?
    private var lastTick: CFTimeInterval?
    private var startEdge: RightKitScreenEdge?
    private var bend: RightKitBorderTrack.Bend?
    private var run = 0

    /// `rests` is how long after a landing ``RightKitBorderDragHost/borderDragRested()`` comes.
    public init(follow: RightKitBorderSpring, settle: RightKitBorderSpring,
                cornerReach: CGFloat, switchMargin: CGFloat, rests: TimeInterval) {
        self.follow = follow
        self.settle = settle
        self.rests = rests
        pointer = RightKitBorderPointer(cornerReach: cornerReach, switchMargin: switchMargin)
    }

    public func begin(pressedAt: CGPoint? = nil) {
        guard !isDragging, !isSettling, let host else { return }
        isDragging = true
        run += 1
        startEdge = host.borderEdge
        host.borderDragBegan()
        guard let screen = host.borderScreen else { return }
        host.borderDragPrepare(on: screen)
        grab(on: screen, pointer: pressedAt ?? NSEvent.mouseLocation)
        travel(on: screen)
    }

    public func move() {
        NSCursor.closedHand.set()
        guard let screen = host?.borderScreen else { return }
        travel(on: screen)
    }

    public func end() {
        guard isDragging, !isSettling, let host else { return }
        host.borderDragReleased()
        guard let screen = host.borderScreen else { finish(); return }
        let track = Self.track(screen)
        var aim = target ?? shown
        if let bend { aim = track.landing(across: bend) { host.borderLength(on: $0) } }
        guard let aim else { finish(); return }
        target = host.borderKeeps(aim, on: track)
            ? aim
            : track.resting(aim, length: { host.borderLength(on: $0) }, trailingRoom: host.borderTrailingRoom)
        isSettling = true
        startFollowing()
    }

    private func grab(on screen: NSScreen, pointer at: CGPoint) {
        guard let host else { return }
        let edge = host.borderEdge
        let middle = host.borderGrab.map { edge.alongDisplay($0.middle, of: $0.panel, on: screen.frame) }
        pointer.grab(at: at, on: screen.frame, edge: edge, middle: middle)
    }

    private func travel(on screen: NSScreen) {
        target = pointer.follow(NSEvent.mouseLocation, on: screen.frame)
        startFollowing()
    }

    private func startFollowing() {
        guard link == nil, let screen = host?.borderScreen else { return }
        let tick = RightKitDisplayTick { [weak self] link in self?.step(at: link.timestamp, duration: link.duration) }
        let next = screen.displayLink(target: tick, selector: #selector(RightKitDisplayTick.tick(_:)))
        next.add(to: .main, forMode: .common)
        link = next
        ticker = tick
        lastTick = nil
    }

    private func stopFollowing() {
        link?.invalidate()
        link = nil
        ticker = nil
        lastTick = nil
    }

    /// One frame of the travel, at the display link's time.
    func step(at timestamp: CFTimeInterval, duration: CFTimeInterval) {
        guard let target, let screen = host?.borderScreen else { return }
        let track = Self.track(screen)
        let elapsed = CGFloat(min(max(timestamp - (lastTick ?? timestamp - duration), 0), 1.0 / 30))
        lastTick = timestamp
        guard let shown else {
            self.shown = target
            velocity = 0
            show(at: target, on: screen)
            return
        }
        let gap = track.shortest(target - shown)
        if abs(gap) < (isSettling ? 0.3 : 0.05), abs(velocity) < (isSettling ? 6 : 1) {
            velocity = 0
            if isSettling { finish() }
            return
        }
        let spring = isSettling ? settle : follow
        let (moved, next) = spring.step(gap: gap, velocity: velocity, elapsed: elapsed)
        velocity = next
        let position = track.wrapped(shown + moved)
        self.shown = position
        show(at: position, on: screen)
    }

    private func show(at position: CGFloat, on screen: NSScreen) {
        guard let host else { return }
        if host.borderKeeps(position, on: Self.track(screen)) {
            uncover(at: position, on: screen)
            host.borderPut(at: position, on: screen)
            return
        }
        bend = host.borderDraw(at: position, velocity: velocity, on: screen)
    }

    private func uncover(at position: CGFloat, on screen: NSScreen) {
        bend = nil
        host?.borderUncover(at: position, on: screen)
    }

    private func stopTravelling() -> CGFloat? {
        stopFollowing()
        let position = target ?? shown
        if let position, let screen = host?.borderScreen {
            shown = position
            show(at: position, on: screen)
        }
        target = nil
        shown = nil
        velocity = 0
        return position
    }

    private func finish() {
        isSettling = false
        run += 1
        let landed = run
        host?.borderDragLanding()
        DispatchQueue.main.asyncAfter(deadline: .now() + rests) { [weak self] in
            MainActor.assumeIsolated {
                guard let self, self.run == landed else { return }
                self.host?.borderDragRested()
            }
        }
        let landing = stopTravelling()
        isDragging = false
        if let landing, let screen = host?.borderScreen { uncover(at: landing, on: screen) }
        if let startEdge, let host, host.borderEdge != startEdge { host.borderDragMovedEdge() }
        startEdge = nil
        host?.borderDragEnded()
    }

    private static func track(_ screen: NSScreen) -> RightKitBorderTrack {
        RightKitBorderTrack(width: screen.frame.width, height: screen.frame.height)
    }
}

@MainActor
private final class RightKitDisplayTick: NSObject {
    private let action: (CADisplayLink) -> Void
    init(_ action: @escaping (CADisplayLink) -> Void) { self.action = action }
    @objc func tick(_ link: CADisplayLink) { action(link) }
}
#endif
