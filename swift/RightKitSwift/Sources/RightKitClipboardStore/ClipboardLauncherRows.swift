#if os(macOS)
import Foundation
import RightKitLauncher

/// The host's words for the clipboard rows of a launcher.
public protocol ClipLauncherWords {
    /// Typed after a clipboard prefix, offers to clear the history.
    var clearWord: String { get }
    var off: RightKitLauncherText { get }
    func entry(_ item: ClipItem) -> RightKitLauncherText
    var openStrip: RightKitLauncherText { get }
    func clear(_ scope: ClipClearScope) -> RightKitLauncherText
    func confirmClear(_ scope: ClipClearScope, count: Int) -> RightKitLauncherText
    /// Part of the row's id.
    func clearID(_ scope: ClipClearScope) -> String
}

extension RightKitLauncherSession {
    /// The history that matches `rest`, the way into the strip, and the ways to clear.
    public func clipRows(_ rest: String, in store: ClipHistoryEngine, isOn: Bool, words: any ClipLauncherWords,
                         openStrip: (@MainActor () -> Void)?,
                         paste: @escaping @MainActor (_ item: ClipItem, _ plain: Bool) -> Void) -> [Row] {
        guard isOn else { return [Row(id: "clip-off", section: .clipboard, words.off) {}] }
        var out = store.search(rest, filters: ClipFilters(), limit: 12).map { item -> Row in
            var row = Row(id: "clip:\(item.id)", section: .clipboard, words.entry(item),
                          image: item.kind == .image ? store.thumbnail(for: item) : nil, clipID: item.id) {
                paste(item, false)
            }
            row.runPlain = { paste(item, true) }
            return row
        }
        if let openStrip {
            out.append(Row(id: "clip-strip", section: .clipboard, words.openStrip, run: openStrip))
        }
        if rest.isEmpty || rest.lowercased().hasPrefix(words.clearWord) {
            out += [ClipClearScope.all, .lastHour, .olderThanDay].map { scope in
                Row(id: scope == .all ? "clip-clear" : "clip-clear-\(words.clearID(scope))", section: .clipboard,
                    words.clear(scope), keepsOpen: true) { [weak self] in
                    self?.confirmClear(scope, of: store, words: words)
                }
            }
        }
        return out
    }

    /// Asks before clearing, with the count as it is now.
    public func confirmClear(_ scope: ClipClearScope, of store: ClipHistoryEngine, words: any ClipLauncherWords) {
        confirm {
            Row(id: "clip-clear-yes", section: .clipboard, words.confirmClear(scope, count: store.clearCount(scope))) {
                store.clearScope(scope)
            }
        }
    }
}
#endif
