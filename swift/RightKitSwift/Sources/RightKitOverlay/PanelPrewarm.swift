#if os(macOS)
import AppKit
import QuartzCore
import SwiftUI

/// Draws a panel once, all but invisible, so that its first real show does not pay for layout.
@MainActor
public enum RightKitPanelPrewarm {
    /// Lays out and caches `host`, then orders `panel` front click-through for one turn of the loop.
    /// `end` runs after that turn; the host calls `finish` there unless the panel was shown meanwhile.
    public static func begin<Content: View>(_ panel: RightKitOverlayPanel, host: NSHostingView<Content>,
                                            place: (RightKitOverlayPanel) -> Void,
                                            end: @escaping @MainActor @Sendable () -> Void) {
        host.layoutSubtreeIfNeeded()
        if let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) {
            host.cacheDisplay(in: host.bounds, to: rep)
        }
        place(panel)
        panel.alphaValue = 0.01
        panel.setClickThrough(true)
        panel.orderFrontRegardless()
        panel.displayIfNeeded()
        CATransaction.flush()
        DispatchQueue.main.async { MainActor.assumeIsolated { end() } }
    }

    /// Makes a warming panel usable again. The caller orders it out or leaves it up.
    public static func finish(_ panel: RightKitOverlayPanel) {
        panel.alphaValue = 1
        panel.setClickThrough(false)
    }
}

public enum RightKitTypedText {
    /// The text a key press would type, nil for shortcuts, control keys and function keys.
    public static func of(_ event: NSEvent) -> String? {
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        guard flags.isSubset(of: [.shift, .capsLock]), let text = event.characters, !text.isEmpty else { return nil }
        for scalar in text.unicodeScalars where scalar.value < 0x20 || scalar.value == 0x7F
            || (0xF700...0xF8FF).contains(scalar.value) { return nil }
        return text
    }
}
#endif
