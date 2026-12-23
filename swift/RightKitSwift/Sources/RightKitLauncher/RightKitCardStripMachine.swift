#if os(macOS)
import AppKit
import Carbon.HIToolbox

public struct RightKitBoardPicker: Equatable, Sendable {
    public var query: String
    public var rows: [Row]
    public var selected: Int

    public init(query: String = "", rows: [Row] = [], selected: Int = 0) {
        self.query = query
        self.rows = rows
        self.selected = selected
    }

    public struct Row: Equatable, Identifiable, Sendable {
        public var id: String
        public var title: String
        public var colour: String?
        public var ticked: Bool
        public var isNew: Bool

        public init(id: String, title: String, colour: String?, ticked: Bool, isNew: Bool = false) {
            self.id = id
            self.title = title
            self.colour = colour
            self.ticked = ticked
            self.isNew = isNew
        }
    }
}

public enum RightKitStripPopover<Filters: Equatable>: Equatable {
    case filters(Filters)
    case context
    case boardColour(board: String, colour: String, hex: String)
    case boardPicker(RightKitBoardPicker)
}

/// A board being named. `board` is nil for a new one.
public struct RightKitStripNameEdit: Equatable, Sendable {
    public var board: String?
    public var text: String
    public var addItem: String?
}

/// The store, the windows and the words behind a ``RightKitCardStripMachine``.
@MainActor
public protocol RightKitCardStripHost: AnyObject {
    associatedtype Filters: Equatable

    var stripIsOpen: Bool { get }
    /// True while an input method holds uncommitted text.
    var stripIsComposing: Bool { get }
    var stripCardCount: Int { get }
    var stripHasSelection: Bool { get }
    /// The tabs that can be chosen, in order.
    var stripTabIDs: [String] { get }
    var stripCurrentTab: String { get }
    var stripFiltersActive: Bool { get }
    var stripBadColourLine: String { get }

    func stripPublish()
    func stripRebuild(keepSelection: Bool)
    func stripClose()
    func stripAnnounceSelection()
    func stripAnnounceTab(_ id: String)
    func stripShowPreview()
    func stripHidePreview()
    func stripFocusSearchInput()
    func stripShowTab(_ id: String)
    func stripResetFilters()
    func stripFilterPanel() -> Filters

    func stripPaste(at position: Int, plain: Bool)
    func stripCopy()
    func stripDeleteSelected()
    func stripTogglePin()
    func stripUndo()
    func stripReorderSelected(by delta: Int)
    func stripReorderBoard(_ id: String, by delta: Int)

    /// Each of these returns the line to flash when it fails.
    func stripRenameBoard(_ id: String, to name: String) -> String?
    func stripCreateBoard(name: String, adding item: String?) -> String?
    func stripRecolourBoard(_ id: String, to hex: String)
    func stripPickerRows(matching query: String) -> [RightKitBoardPicker.Row]
    func stripPick(_ row: RightKitBoardPicker.Row) -> String?
}

/// The keyboard and focus state of a strip of cards with boards: search, selection, popovers,
/// board naming, confirmation and the footer flash.
@MainActor
public final class RightKitCardStripMachine<Host: RightKitCardStripHost> {
    public weak var host: Host?

    public private(set) var query = ""
    public private(set) var querySelected = false
    public private(set) var searchOpen = false
    public private(set) var composition = ""
    /// `cards`, `search`, `filter` or `tab:<id>`.
    public private(set) var focus = "cards"
    public var selected = 0
    public private(set) var popover: RightKitStripPopover<Host.Filters>?
    public private(set) var previewOpen = false
    public private(set) var nameEdit: RightKitStripNameEdit?
    public private(set) var confirm: (message: String, run: () -> Void)?
    public private(set) var flash: (text: String, alert: Bool)?
    private var flashWork: DispatchWorkItem?
    private var pickerSelected = 0
    private let nameLimit: Int
    private let newTabID: String

    public init(nameLimit: Int, newTabID: String) {
        self.nameLimit = nameLimit
        self.newTabID = newTabID
    }

    public var queryIsEmpty: Bool { query.trimmingCharacters(in: .whitespaces).isEmpty }

    /// The state a freshly opened strip starts from.
    public func reset() {
        query = ""
        querySelected = false
        searchOpen = false
        popover = nil
        previewOpen = false
        nameEdit = nil
        confirm = nil
        flash = nil
        focus = "cards"
        selected = 0
    }

    public func closed() {
        flashWork?.cancel()
        previewOpen = false
        popover = nil
    }

    /// Keeps the selection on the card holding `previous` after the cards were rebuilt.
    public func restoreSelection(previous: String?, cards: [(id: String, members: [String])], keep: Bool) {
        if let previous, let index = cards.firstIndex(where: { $0.id == previous || $0.members.contains(previous) }) {
            selected = index
        } else if keep {
            selected = min(selected, max(cards.count - 1, 0))
        } else {
            selected = 0
        }
        if cards.isEmpty { selected = -1 } else if selected < 0 { selected = 0 }
    }

    public func select(_ index: Int) {
        guard let host, (0..<host.stripCardCount).contains(index), index != selected else { return }
        selected = index
        focus = "cards"
        host.stripPublish()
        host.stripAnnounceSelection()
        if previewOpen { host.stripShowPreview() }
    }

    public func openSearch() {
        searchOpen = true
        focus = "search"
        host?.stripPublish()
    }

    public func chooseTab(_ id: String) {
        guard let host, id != newTabID else { return }
        host.stripShowTab(id)
        focus = "cards"
        popover = nil
        host.stripRebuild(keepSelection: false)
        host.stripAnnounceTab(id)
    }

    public func toggleFilters() {
        guard let host else { return }
        if case .filters = popover { popover = nil } else { popover = .filters(host.stripFilterPanel()) }
        host.stripPublish()
    }

    public func filtersChanged() {
        guard let host else { return }
        if case .filters = popover { popover = .filters(host.stripFilterPanel()) }
        host.stripRebuild(keepSelection: false)
    }

    public func setPreview(_ on: Bool) {
        guard let host else { return }
        previewOpen = on && host.stripHasSelection
        if previewOpen { host.stripShowPreview() } else { host.stripHidePreview() }
    }

    public func ask(_ message: String, _ run: @escaping () -> Void) {
        confirm = (message, run)
        host?.stripPublish()
    }

    public func showFlash(_ text: String, alert: Bool, seconds: TimeInterval, then: (@MainActor () -> Void)? = nil) {
        flashWork?.cancel()
        flash = (text, alert)
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.flash = nil
                then?()
                if self.host?.stripIsOpen == true { self.host?.stripPublish() }
            }
        }
        flashWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: work)
        host?.stripPublish()
    }

    public func clearFlash() { flash = nil }

    public func searchCommitted(_ text: String) {
        composition = ""
        if querySelected { query = ""; querySelected = false }
        query += text
        searchOpen = true
        popover = nil
        host?.stripRebuild(keepSelection: false)
    }

    public func compositionChanged(_ text: String) {
        composition = text
        host?.stripPublish()
    }

    public func beginNewBoard(adding item: String?) {
        nameEdit = RightKitStripNameEdit(board: nil, text: "", addItem: item)
        popover = nil
        host?.stripPublish()
    }

    public func beginRename(_ id: String, current name: String) {
        nameEdit = RightKitStripNameEdit(board: id, text: name, addItem: nil)
        popover = nil
        host?.stripPublish()
    }

    public func beginColour(_ id: String, current colour: String) {
        popover = .boardColour(board: id, colour: colour, hex: "")
        host?.stripPublish()
    }

    public func recolour(to hex: String) {
        guard let host, case .boardColour(let board, _, _) = popover else { return }
        host.stripRecolourBoard(board, to: hex)
        popover = .boardColour(board: board, colour: hex, hex: "")
        host.stripRebuild(keepSelection: true)
    }

    public func openBoardPicker() {
        guard let host, host.stripHasSelection else { return }
        pickerSelected = 0
        popover = .boardPicker(picker(query: ""))
        host.stripPublish()
    }

    public func pickBoard(at index: Int) {
        guard let host, case .boardPicker(let current) = popover, current.rows.indices.contains(index),
              host.stripHasSelection else { return }
        if let problem = host.stripPick(current.rows[index]) {
            showFlash(problem, alert: true, seconds: 3)
            return
        }
        popover = nil
        host.stripRebuild(keepSelection: true)
    }

    public func handle(_ event: NSEvent) -> Bool {
        guard let host else { return false }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let command = flags.contains(.command)
        let shift = flags.contains(.shift)
        let option = flags.contains(.option)
        let control = flags.contains(.control)
        let code = Int(event.keyCode)

        if host.stripIsComposing { return false }
        if code == kVK_Escape { return escape() }

        if let confirm {
            if code == kVK_Return || code == kVK_ANSI_KeypadEnter {
                self.confirm = nil
                confirm.run()
                host.stripPublish()
            }
            return true
        }

        if nameEdit != nil, handleBoardName(event, code: code) { return true }
        if case .boardColour = popover, handleHex(event, code: code) { return true }
        if case .boardPicker = popover, handlePicker(event, code: code, command: command) { return true }

        if command {
            return handleCommand(event, code: code, shift: shift, option: option)
        }
        if control { return false }

        switch code {
        case kVK_Return, kVK_ANSI_KeypadEnter:
            return activate(shift: shift, option: option)
        case kVK_LeftArrow, kVK_UpArrow:
            move(-1)
            return true
        case kVK_RightArrow, kVK_DownArrow:
            move(1)
            return true
        case kVK_Home:
            moveTo(first: true)
            return true
        case kVK_End:
            moveTo(first: false)
            return true
        case kVK_Tab:
            cycleFocus(backwards: shift)
            return true
        case kVK_Space:
            if queryIsEmpty, !searchOpen {
                setPreview(!previewOpen)
                return true
            }
        case kVK_Delete, kVK_ForwardDelete:
            if queryIsEmpty {
                host.stripDeleteSelected()
            } else if querySelected {
                query = ""
                querySelected = false
                host.stripRebuild(keepSelection: false)
            } else {
                query.removeLast()
                host.stripRebuild(keepSelection: false)
            }
            return true
        default:
            break
        }
        if printable(event) != nil {
            searchOpen = true
            popover = nil
            host.stripFocusSearchInput()
            host.stripPublish()
        }
        return false
    }

    private func printable(_ event: NSEvent) -> String? {
        guard let text = event.characters, !text.isEmpty else { return nil }
        let allowed = text.unicodeScalars.allSatisfy {
            $0.value >= 32 && $0.value != 127 && !(0xF700...0xF8FF).contains($0.value)
        }
        return allowed ? text : nil
    }

    private func escape() -> Bool {
        guard let host else { return true }
        if confirm != nil { confirm = nil; host.stripPublish(); return true }
        if nameEdit != nil { nameEdit = nil; host.stripPublish(); return true }
        if popover != nil { popover = nil; host.stripPublish(); return true }
        if previewOpen { setPreview(false); return true }
        if !queryIsEmpty || searchOpen || host.stripFiltersActive {
            query = ""
            querySelected = false
            searchOpen = false
            host.stripResetFilters()
            focus = "cards"
            host.stripRebuild(keepSelection: false)
            return true
        }
        host.stripClose()
        return true
    }

    private func handleCommand(_ event: NSEvent, code: Int, shift: Bool, option: Bool) -> Bool {
        guard let host else { return false }
        if shift, !option {
            let chars = event.charactersIgnoringModifiers ?? ""
            let next = code == kVK_ANSI_RightBracket || chars == "]" || chars == "}"
            let previous = code == kVK_ANSI_LeftBracket || chars == "[" || chars == "{"
            if next || previous {
                cycleTab(by: next ? 1 : -1)
                return true
            }
        }
        let digits = [kVK_ANSI_1, kVK_ANSI_2, kVK_ANSI_3, kVK_ANSI_4, kVK_ANSI_5,
                      kVK_ANSI_6, kVK_ANSI_7, kVK_ANSI_8, kVK_ANSI_9]
        if let at = digits.firstIndex(of: code) {
            if shift { return true }
            host.stripPaste(at: at, plain: option)
            return true
        }
        if option, code == kVK_LeftArrow || code == kVK_RightArrow {
            reorder(by: code == kVK_LeftArrow ? -1 : 1)
            return true
        }
        if code == kVK_Delete || code == kVK_ForwardDelete {
            host.stripDeleteSelected()
            return true
        }
        switch event.charactersIgnoringModifiers?.lowercased() ?? "" {
        case "p": host.stripTogglePin()
        case "b": openBoardPicker()
        case "y": setPreview(!previewOpen)
        case "f": openSearch()
        case "a":
            if searchOpen || !queryIsEmpty { querySelected = !query.isEmpty; host.stripPublish() }
        case "c": host.stripCopy()
        case "z": host.stripUndo()
        default: return false
        }
        return true
    }

    private func cycleTab(by delta: Int) {
        guard let host else { return }
        let ids = host.stripTabIDs
        guard ids.count > 1 else { return }
        let at = ids.firstIndex(of: host.stripCurrentTab) ?? 0
        chooseTab(ids[(at + delta + ids.count) % ids.count])
    }

    private func activate(shift: Bool, option: Bool) -> Bool {
        if focus.hasPrefix("tab:") {
            chooseTab(String(focus.dropFirst(4)))
            return true
        }
        if focus == "search" { openSearch(); return true }
        if focus == "filter" { toggleFilters(); return true }
        if option { host?.stripCopy(); return true }
        host?.stripPaste(at: selected, plain: shift)
        return true
    }

    private func move(_ delta: Int) {
        guard let host else { return }
        if focus.hasPrefix("tab:") {
            let ids = host.stripTabIDs
            let current = String(focus.dropFirst(4))
            if let at = ids.firstIndex(of: current) {
                let next = min(max(at + delta, 0), ids.count - 1)
                focus = "tab:" + ids[next]
                host.stripPublish()
            }
            return
        }
        let count = host.stripCardCount
        guard count > 0 else { return }
        select(min(max(selected + delta, 0), count - 1))
    }

    private func moveTo(first: Bool) {
        guard let count = host?.stripCardCount, count > 0 else { return }
        select(first ? 0 : count - 1)
    }

    private func cycleFocus(backwards: Bool) {
        guard let host else { return }
        let order = ["cards"] + host.stripTabIDs.map { "tab:" + $0 } + ["search", "filter"]
        let at = order.firstIndex(of: focus) ?? 0
        let next = (at + (backwards ? order.count - 1 : 1)) % order.count
        focus = order[next]
        host.stripPublish()
    }

    private func reorder(by delta: Int) {
        if focus.hasPrefix("tab:") {
            host?.stripReorderBoard(String(focus.dropFirst(4)), by: delta)
            return
        }
        host?.stripReorderSelected(by: delta)
    }

    private func handleBoardName(_ event: NSEvent, code: Int) -> Bool {
        guard let host, var edit = nameEdit else { return false }
        switch code {
        case kVK_Return, kVK_ANSI_KeypadEnter:
            let name = edit.text.trimmingCharacters(in: .whitespaces)
            let problem: String?
            if let board = edit.board {
                problem = host.stripRenameBoard(board, to: name)
            } else {
                problem = host.stripCreateBoard(name: name, adding: edit.addItem)
            }
            if let problem {
                showFlash(problem, alert: true, seconds: 3)
                return true
            }
            nameEdit = nil
            host.stripRebuild(keepSelection: true)
        case kVK_Delete:
            if !edit.text.isEmpty { edit.text.removeLast() }
            nameEdit = edit
            host.stripPublish()
        default:
            guard let text = printable(event) else { return true }
            if edit.text.count < nameLimit { edit.text += text }
            nameEdit = edit
            host.stripPublish()
        }
        return true
    }

    private func handleHex(_ event: NSEvent, code: Int) -> Bool {
        guard let host, case .boardColour(let board, let colour, var hex) = popover else { return false }
        switch code {
        case kVK_Return, kVK_ANSI_KeypadEnter:
            let digits = hex.replacingOccurrences(of: "#", with: "")
            if digits.count == 6, UInt32(digits, radix: 16) != nil {
                host.stripRecolourBoard(board, to: "#" + digits.uppercased())
                popover = nil
                host.stripRebuild(keepSelection: true)
            } else {
                showFlash(host.stripBadColourLine, alert: true, seconds: 3)
            }
        case kVK_Delete:
            if !hex.isEmpty { hex.removeLast() }
            popover = .boardColour(board: board, colour: colour, hex: hex)
            host.stripPublish()
        default:
            if let text = printable(event) {
                let ok = text.allSatisfy { $0 == "#" || $0.isHexDigit }
                if ok, hex.count < 7 { hex += text }
                popover = .boardColour(board: board, colour: colour, hex: hex)
                host.stripPublish()
            }
        }
        return true
    }

    private func picker(query: String) -> RightKitBoardPicker {
        let rows = host?.stripPickerRows(matching: query) ?? []
        pickerSelected = min(pickerSelected, max(rows.count - 1, 0))
        return RightKitBoardPicker(query: query, rows: rows, selected: pickerSelected)
    }

    private func handlePicker(_ event: NSEvent, code: Int, command: Bool) -> Bool {
        guard let host, case .boardPicker(let current) = popover else { return false }
        if command { return false }
        switch code {
        case kVK_Return, kVK_ANSI_KeypadEnter:
            pickBoard(at: current.selected)
        case kVK_UpArrow:
            pickerSelected = max(0, current.selected - 1)
            popover = .boardPicker(picker(query: current.query))
            host.stripPublish()
        case kVK_DownArrow:
            pickerSelected = min(max(current.rows.count - 1, 0), current.selected + 1)
            popover = .boardPicker(picker(query: current.query))
            host.stripPublish()
        case kVK_Delete:
            var query = current.query
            if !query.isEmpty { query.removeLast() }
            popover = .boardPicker(picker(query: query))
            host.stripPublish()
        default:
            if let text = printable(event) {
                popover = .boardPicker(picker(query: current.query + text))
                host.stripPublish()
            }
        }
        return true
    }
}

public enum RightKitCardRuns {
    /// Neighbouring items that stack on the first: `head` gives the stack an item opens, nil for none,
    /// and `member` the stack an item belongs to.
    public static func group<Item>(_ items: [Item], head: (Item) -> String?,
                                   member: (Item) -> String?) -> [Range<Int>] {
        var out: [Range<Int>] = []
        var index = 0
        while index < items.count {
            var next = index + 1
            if let stack = head(items[index]) {
                while next < items.count, member(items[next]) == stack { next += 1 }
            }
            out.append(index..<next)
            index = next
        }
        return out
    }
}

public enum RightKitListOrder {
    /// `ids` with `id` moved to position `target`, or nil when nothing moves.
    public static func moving(_ id: String, to target: Int, in ids: [String]) -> [String]? {
        guard let from = ids.firstIndex(of: id), from != target, ids.indices.contains(target) else { return nil }
        var next = ids
        next.remove(at: from)
        next.insert(id, at: target)
        return next
    }
}
extension Set {
    /// A click picks `element` alone, or clears it when it already stands alone; `adding` toggles it
    /// among the others.
    public mutating func rightKitPick(_ element: Element, adding: Bool) {
        if adding {
            if contains(element) { remove(element) } else { insert(element) }
        } else if self == [element] {
            self = []
        } else {
            self = [element]
        }
    }
}
#endif
