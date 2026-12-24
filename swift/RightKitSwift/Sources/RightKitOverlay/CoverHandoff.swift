#if os(macOS)
import AppKit
import SwiftUI

/// Hands a panel's drawing to a cover over the whole display and back. The panel goes a turn after
/// the cover has drawn and the cover empties a turn after the panel is back, so neither flashes.
@MainActor
public final class RightKitCoverHandoff<Content: View> {
    private let level: NSWindow.Level
    private let empty: (NSScreen) -> Content
    private var cover: RightKitDisplayCover<Content>?
    public private(set) var isCovering = false

    public init(level: NSWindow.Level, empty: @escaping (NSScreen) -> Content) {
        self.level = level
        self.empty = empty
    }

    /// Makes the cover for `screen` and puts it up empty.
    public func prepare(on screen: NSScreen) {
        let made = make(on: screen)
        made.prepare()
        cover = made
    }

    /// Draws `view` on the cover. `panel` is the window it takes over from.
    public func draw(_ view: Content, on screen: NSScreen, from panel: @escaping @MainActor () -> NSWindow?) {
        let drawing = cover ?? {
            let made = make(on: screen)
            cover = made
            return made
        }()
        drawing.show(view)
        guard !isCovering else { return }
        isCovering = true
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                guard let self, self.isCovering else { return }
                panel()?.alphaValue = 0
            }
        }
    }

    /// Shows `panel` again after `placing` has put it where it belongs.
    public func giveBack(to panel: NSWindow?, placing: () -> Void) {
        guard isCovering else { return }
        isCovering = false
        placing()
        panel?.alphaValue = 1
        let drawn = cover
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                guard self?.isCovering == false else { return }
                drawn?.clear()
            }
        }
    }

    public func end() {
        cover?.hide()
        cover = nil
    }

    private func make(on screen: NSScreen) -> RightKitDisplayCover<Content> {
        RightKitDisplayCover(screen: screen, level: level) { [empty] in empty(screen) }
    }
}
#endif
