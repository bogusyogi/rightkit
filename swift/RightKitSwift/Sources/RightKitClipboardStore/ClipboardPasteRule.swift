#if os(macOS)
import AppKit
import Foundation
import RightKitLauncher

extension ClipHistoryEngine {
    /// Puts `item` back into use: writes it, marks it used and hands `send` the step that puts the
    /// earlier pasteboard back. False, with nothing marked or sent, when the item cannot be read.
    ///
    /// - Parameters:
    ///   - plain: asks for the other of plain and formatted than `plainDefault`. Images ignore both.
    ///   - pastes: false copies only, so `send` is not called.
    ///   - restores: whether the pasteboard from before the write is remembered when pasting.
    ///   - used: runs after the item is marked used, whether or not it is then pasted.
    ///   - send: sends the paste keystroke, then calls `restore` if it went out.
    @discardableResult
    public func paste(_ item: ClipItem, plain: Bool, plainDefault: Bool, pastes: Bool, restores: Bool,
                      used: () -> Void = {},
                      send: (_ restore: @escaping @MainActor () -> Void) -> Void) -> Bool {
        let effectivePlain = plainDefault ? !plain : plain
        let pasteboard = configuration.pasteboard
        let saved = restores && pastes ? RightKitPasteboardRestore.snapshot(of: pasteboard) : nil
        guard write(item, plain: effectivePlain && item.kind != .image) else { return false }
        let written = pasteboard.changeCount
        markUsed(item.id)
        used()
        guard pastes else { return true }
        send {
            if let saved {
                RightKitPasteboardRestore.restore(saved, ifChangeCount: written,
                                                  on: pasteboard) { [weak self] in
                    self?.noteOwnWrite()
                }
            }
        }
        return true
    }
}
#endif
