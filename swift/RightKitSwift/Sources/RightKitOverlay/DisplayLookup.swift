#if os(macOS)
import AppKit
import Combine

/// Which screen a point is on, in AppKit's screen order. Panels that open where the pointer is
/// (a launcher, a strip, a wheel, a card) all ask the same question; the host keeps its own
/// fallback (`NSScreen.main`, the first screen) and its placement.
public enum RightKitDisplayLookup {
    /// How a screen's frame is tested against the point.
    public enum Containment: Sendable {
        /// `CGRect.contains`: the minimum edges are inside, the maximum edges are not.
        case frameContains
        /// `NSMouseInRect(point, frame, false)`, the rule for a mouse location in unflipped
        /// screen coordinates.
        case mouseInRect
    }

    /// The `pinned` screen while it is attached, else the `active` one, else the first.
    public static func preferred<Screen>(_ screens: [Screen], pinned: String?, id: (Screen) -> String?,
                                         active: Screen?) -> Screen? {
        if let pinned, let selected = screens.first(where: { id($0) == pinned }) {
            return selected
        }
        return active ?? screens.first
    }

    /// `screen` while it is still attached.
    @MainActor
    public static func attached(_ screen: NSScreen?) -> NSScreen? {
        NSScreen.screens.first { $0 === screen }
    }

    /// Calls `action` when displays come, go or change, for as long as the answer is kept.
    @MainActor
    public static func onChange(_ action: @escaping @MainActor () -> Void) -> AnyCancellable {
        NotificationCenter.default.publisher(for: NSApplication.didChangeScreenParametersNotification)
            .sink { _ in MainActor.assumeIsolated { action() } }
    }

    /// The first screen, in `NSScreen.screens` order, whose frame holds the point; nil when none
    /// does or there are no screens.
    ///
    /// `point` is evaluated for each screen visited and not at all when there are no screens, so a
    /// caller can pass `NSEvent.mouseLocation` to read the pointer as each screen is tested, or a
    /// point it captured earlier. The search stops at the first match.
    @MainActor
    public static func screen(
        at point: @autoclosure () -> NSPoint,
        containment: Containment = .frameContains
    ) -> NSScreen? {
        NSScreen.screens.first { screen in
            switch containment {
            case .frameContains: screen.frame.contains(point())
            case .mouseInRect: NSMouseInRect(point(), screen.frame, false)
            }
        }
    }
}
#endif
