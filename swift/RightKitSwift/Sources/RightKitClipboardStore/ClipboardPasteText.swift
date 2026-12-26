#if os(macOS)
import AppKit
import RightKitLauncher

extension ClipHistoryEngine {
    /// Pastes `text` into `app` as the host's own write, so it is not captured as a new item.
    public func paste(text: String, into app: NSRunningApplication?) {
        paste(text: text) { RightKitLauncherActions.sendPaste(into: app) }
    }

    func paste(text: String, send: () -> Void) {
        RightKitLauncherActions.copy(text, to: configuration.pasteboard)
        noteOwnWrite()
        send()
    }
}

extension ClipItem {
    /// What names the item on one line: an image by its size in pixels when both sides are known, files
    /// by the first name, else the first line of the text, and `kindName` when there is none.
    public func lineTitle(kindName: String, image: (_ pixels: (width: Int, height: Int)?) -> String) -> String {
        switch kind {
        case .image:
            return image(meta.width.flatMap { width in meta.height.map { (width: width, height: $0) } })
        case .file:
            return meta.names?.first ?? preview
        case .text, .link, .colour, .code, .rich:
            return firstLine.isEmpty ? kindName : firstLine
        }
    }
}
#endif
