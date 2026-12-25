#if os(macOS)
import AppKit
import SwiftUI

/// One surface per display, kept in step as displays come and go.
@MainActor
public final class RightKitDisplayFleet<Surface: AnyObject> {
    public private(set) var surfaces: [RightKitOverlayDisplayID: Surface] = [:]
    private let make: (NSScreen) -> Surface
    private let move: (Surface, NSScreen) -> Void
    private let retire: (Surface) -> Void
    private var reportedHidden = false

    public init(make: @escaping (NSScreen) -> Surface, move: @escaping (Surface, NSScreen) -> Void,
                retire: @escaping (Surface) -> Void) {
        self.make = make
        self.move = move
        self.retire = retire
    }

    /// `single` keeps one surface and moves it. Displays that share an id leave one surface, on
    /// `fallback`. True when surfaces were matched to displays one by one.
    @discardableResult
    public func reconcile(desired: [NSScreen], single: Bool, fallback: () -> NSScreen?) -> Bool {
        let ids = desired.map(RightKitOverlayDisplays.id(of:))
        let plan = RightKitOverlayDisplays.orderedPlan(current: surfaces.keys, desired: ids)
        if plan.hasDuplicates {
            removeAll()
            if let screen = fallback() { surfaces[RightKitOverlayDisplays.id(of: screen)] = make(screen) }
            return false
        }
        if single, surfaces.count == 1, let screen = desired.first, let surface = surfaces.values.first {
            move(surface, screen)
            return false
        }
        for id in plan.remove {
            if let surface = surfaces[id] { retire(surface) }
            surfaces[id] = nil
        }
        for (screen, id) in zip(desired, ids) where plan.add.contains(id) {
            surfaces[id] = make(screen)
        }
        return true
    }

    /// Keeps a surface on every screen, or on the preferred one alone.
    @discardableResult
    public func reconcile(screens: [NSScreen], single: Bool, preferred: () -> NSScreen?) -> Bool {
        let desired = single ? preferred().map { [$0] } ?? [] : screens
        return reconcile(desired: desired, single: single, fallback: preferred)
    }

    /// The surface whose screen holds `point`.
    public func surface(at point: NSPoint, screen: (Surface) -> NSScreen?) -> Surface? {
        surfaces.values.first { screen($0)?.frame.contains(point) == true }
    }

    /// Hidden by choice, or every surface has given way. Answers only when that changed.
    public func hiddenChange(chosen: Bool, givenWay: (Surface) -> Bool) -> Bool? {
        let hidden = chosen || allSatisfy(givenWay)
        guard hidden != reportedHidden else { return nil }
        reportedHidden = hidden
        return hidden
    }

    public func removeAll() {
        for surface in surfaces.values { retire(surface) }
        surfaces.removeAll()
    }

    public func allSatisfy(_ test: (Surface) -> Bool) -> Bool {
        !surfaces.isEmpty && surfaces.values.allSatisfy(test)
    }
}

/// What the pointer is over, joined over several surfaces. Reports a watched id when it starts or
/// stops being hovered on any of them.
@MainActor
public final class RightKitJoinedHover {
    private let watched: [String]
    private let report: (String, Bool) -> Void
    private var hovered: [ObjectIdentifier: String] = [:]
    private var reported: Set<String> = []

    public init(watching ids: [String], report: @escaping (String, Bool) -> Void) {
        watched = ids
        self.report = report
    }

    public func note(_ id: String?, on surface: AnyObject) { hovered[ObjectIdentifier(surface)] = id }

    /// Forgets surfaces that are not in `live`, then reports what changed.
    public func settle<Surface: AnyObject>(live: some Sequence<Surface>) {
        let live = Set(live.map { ObjectIdentifier($0) })
        hovered = hovered.filter { live.contains($0.key) }
        for id in watched {
            let isHovered = hovered.values.contains(id)
            guard isHovered != reported.contains(id) else { continue }
            if isHovered { reported.insert(id) } else { reported.remove(id) }
            report(id, isHovered)
        }
    }
}

/// A click-through panel over a whole display. It is made on first use and can stay up empty, so that
/// the next view shows without a delay.
@MainActor
public final class RightKitDisplayCover<Content: View> {
    public let screen: NSScreen
    private let level: NSWindow.Level
    private let empty: () -> Content
    private var panel: RightKitOverlayPanel?
    private var hosting: NSHostingView<Content>?

    public init(screen: NSScreen, level: NSWindow.Level, empty: @escaping () -> Content) {
        self.screen = screen
        self.level = level
        self.empty = empty
    }

    public func show(_ view: Content) {
        if let hosting {
            hosting.rootView = view
            return
        }
        let frame = screen.frame
        let hostingView = NSHostingView(rootView: view)
        let panel = RightKitOverlayPanel(
            contentRect: frame,
            kind: .notch,
            configuration: RightKitOverlayPanelConfiguration(
                level: level,
                collectionBehavior: RightKitOverlayPanelConfiguration.stationaryFullScreenAuxiliary,
                canBecomeKey: false,
                animationBehavior: .none,
                startsClickThrough: true))
        panel.contentView = hostingView
        panel.setFrame(frame, display: false)
        panel.orderFront(nil)
        self.panel = panel
        hosting = hostingView
    }

    public func prepare() { show(empty()) }

    public func clear() { hosting?.rootView = empty() }

    public func hide() {
        panel?.orderOut(nil)
        panel = nil
        hosting = nil
    }
}

/// Moves a panel with a fade out, a jump and a beat before it goes on. A newer move replaces one
/// under way.
@MainActor
public final class RightKitPanelJump {
    private let fade: TimeInterval
    private let beat: TimeInterval
    private var latest = 0

    public init(fade: TimeInterval, beat: TimeInterval) {
        self.fade = fade
        self.beat = beat
    }

    /// Jumps a panel that opens and folds: it lands folded and opens again if it was open.
    public func run(_ panel: NSPanel, reopening wasOpen: Bool, move: @escaping @MainActor () -> Void,
                    setOpen: @escaping @MainActor (Bool) -> Void) {
        var reopen: (@MainActor () -> Void)?
        if wasOpen { reopen = { setOpen(true) } }
        run(panel, jump: { move(); setOpen(false) }, then: reopen)
    }

    public func run(_ panel: NSPanel, jump: @escaping @MainActor () -> Void, then: (@MainActor () -> Void)?) {
        latest += 1
        let run = latest
        NSAnimationContext.runAnimationGroup { context in
            context.duration = fade
            panel.animator().alphaValue = 0
        } completionHandler: { [weak self] in
            MainActor.assumeIsolated {
                guard let self, run == self.latest else { return }
                jump()
                panel.alphaValue = 1
                guard let then else { return }
                DispatchQueue.main.asyncAfter(deadline: .now() + self.beat) {
                    MainActor.assumeIsolated {
                        if run == self.latest { then() }
                    }
                }
            }
        }
    }
}
#endif
