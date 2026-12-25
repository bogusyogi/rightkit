#if os(macOS)
import AppKit

/// A container that never takes the mouse itself: a point none of its subviews wants falls through.
open class RightKitPassThroughView: NSView {
    open override func hitTest(_ point: NSPoint) -> NSView? {
        let hit = super.hitTest(point)
        return hit === self ? nil : hit
    }
}
#endif
