#if os(macOS)
import AppKit
import Foundation
import Observation
import RightKitLauncher

/// The windows behind a ``ClipStripSession``.
@MainActor
public protocol ClipStripSurface: AnyObject {
    var stripIsOpen: Bool { get }
    var stripIsComposing: Bool { get }
    func stripPublish()
    func stripClose()
    func stripAnnounce(_ text: String)
    func stripShowPreview()
    func stripHidePreview()
    func stripFocusSearchInput()
    /// Sends the paste keystroke to the app in front before the strip, then calls `restore`.
    func stripSendPaste(restore: @escaping @MainActor () -> Void)
}

/// The rules of a clipboard strip: filters, cards, delete and undo, paste and restore, and boards.
@MainActor
@Observable
public final class ClipStripSession: RightKitCardStripHost {
    public let machine = RightKitCardStripMachine<ClipStripSession>(nameLimit: 40, newTabID: "new")
    @ObservationIgnored public weak var surface: ClipStripSurface?
    /// The settings the strip acts on.
    @ObservationIgnored public var settings = ClipEngineSettings()
    /// False when choosing a card only copies it.
    @ObservationIgnored public var pastes = true

    private let store: ClipHistoryEngine
    private let wording: ClipStripWording
    private let lastBoardKey: String
    private let newBoardColour: String

    private var filters = ClipFilters()
    private var customDate: (from: Date, to: Date)? = nil
    private var results: [ClipItem] = []
    public private(set) var cards: [ClipCard] = []
    private var undo: ClipUndo? = nil
    @ObservationIgnored private var iconPaths: [String: String] = [:]
    private var sessionBoard: String? = nil

    public init(store: ClipHistoryEngine, wording: ClipStripWording, lastBoardKey: String, newBoardColour: String) {
        self.store = store
        self.wording = wording
        self.lastBoardKey = lastBoardKey
        self.newBoardColour = newBoardColour
        machine.host = self
    }

    /// Call before the strip is marked open and rebuilt.
    public func opening() {
        machine.reset()
        filters = ClipFilters()
        if settings.rememberBoard, sessionBoard == nil {
            sessionBoard = UserDefaults.standard.string(forKey: lastBoardKey)
        }
        filters.board = validBoard(sessionBoard)
    }

    public func closed() {
        machine.closed()
        undo = nil
        if let key = filters.board, settings.rememberBoard {
            UserDefaults.standard.set(key, forKey: lastBoardKey)
        } else if settings.rememberBoard {
            UserDefaults.standard.removeObject(forKey: lastBoardKey)
        }
        sessionBoard = filters.board
    }

    public func select(itemID: String) {
        guard let index = cards.firstIndex(where: { $0.id == itemID }) else { return }
        machine.selected = index
        surface?.stripPublish()
    }

    private func validBoard(_ id: String?) -> String? {
        guard let id else { return nil }
        if id == "pinned" || store.boards.contains(where: { $0.id == id }) { return id }
        return nil
    }

    private var selectedCard: ClipCard? {
        cards.indices.contains(machine.selected) ? cards[machine.selected] : nil
    }

    public var selectedItem: ClipItem? { selectedCard?.item }

    public func rebuild(keepSelection: Bool) {
        let previous = keepSelection ? selectedItem?.id : nil
        results = store.loadState == .newer || store.loadState == .unreadable
            ? [] : store.search(machine.query, filters: effectiveFilters, limit: nil)
        let grouping = machine.queryIsEmpty && filters.kinds.isEmpty && filters.apps.isEmpty
            && filters.date == .any && filters.stackId == nil
        cards = makeCards(from: results, grouping: grouping)
        machine.restoreSelection(previous: previous, cards: cards.map { ($0.id, $0.stackMembers) }, keep: keepSelection)
        surface?.stripPublish()
    }

    private var effectiveFilters: ClipFilters {
        var f = filters
        if let customDate { f.date = .range(from: customDate.from, to: customDate.to) }
        return f
    }

    private func makeCards(from items: [ClipItem], grouping: Bool) -> [ClipCard] {
        RightKitCardRuns.group(items, head: { grouping && $0.kind == .image ? $0.meta.stackId : nil },
                               member: { $0.meta.stackId })
            .map { run in
                var data = card(for: items[run.lowerBound])
                data.stackCount = run.count
                data.stackMembers = items[run].map(\.id)
                return data
            }
    }

    private func card(for item: ClipItem) -> ClipCard {
        var data = ClipCard(item: item, appColour: store.appColourHex(for: item.sourceApp))
        if item.kind == .image { data.thumb = store.thumbnail(for: item) }
        if item.kind == .file {
            if iconPaths[item.id] == nil, let path = store.files(for: item).first { iconPaths[item.id] = path }
            data.iconPath = iconPaths[item.id]
        }
        data.boardDots = item.boards.compactMap { id in store.boards.first { $0.id == id }?.colour }
        return data
    }

    private var tabs: [ClipTab] {
        var out = [
            ClipTab(id: "history", title: wording.history(), colour: nil, selected: filters.board == nil),
            ClipTab(id: "pinned", title: wording.pinned(), colour: nil, selected: filters.board == "pinned"),
        ]
        for board in store.boards.sorted(by: { $0.order < $1.order }) {
            var tab = ClipTab(id: board.id, title: board.name, colour: board.colour,
                              selected: filters.board == board.id)
            if let edit = machine.nameEdit, edit.board == board.id { tab.editing = edit.text }
            out.append(tab)
        }
        if let edit = machine.nameEdit, edit.board == nil {
            out.append(ClipTab(id: "new", title: wording.newBoard(), colour: newBoardColour,
                               selected: false, editing: edit.text))
        }
        return out
    }

    public func state() -> ClipStripState {
        var c = ClipStripState()
        c.tabs = tabs
        c.query = machine.query
        c.chips = ClipHistoryEngine.parse(query: machine.query).chips
        c.searchOpen = machine.searchOpen || !machine.query.isEmpty
        c.querySelected = machine.querySelected
        c.composition = machine.composition
        c.filtersActive = !filters.kinds.isEmpty || !filters.apps.isEmpty || filters.date != .any
            || customDate != nil
        c.cards = cards
        c.selected = machine.selected
        c.total = results.count
        c.focus = machine.focus
        c.popover = machine.popover

        if let confirm = machine.confirm {
            c.footer = confirm.message
        } else if store.loadState == .lockedElsewhere {
            c.footer = wording.lockedElsewhere()
            c.footerAlert = true
        } else if let flash = machine.flash {
            c.footer = flash.text
            c.footerAlert = flash.alert
        } else if let over = store.protectedOverCapBytes {
            c.footer = wording.protectedOverCap(Self.megabytes(over))
        } else if !machine.queryIsEmpty || c.filtersActive || filters.stackId != nil {
            c.footer = wording.itemCount(results.count)
        }

        if store.loadState == .newer {
            c.message = wording.newerHistory()
        } else if store.loadState == .unreadable {
            c.message = wording.unreadableHistory()
            c.stripAction = wording.showFolder()
        } else if cards.isEmpty {
            if filters.board == "pinned", machine.queryIsEmpty, !c.filtersActive {
                c.message = wording.nothingPinned()
                c.detail = wording.nothingPinnedDetail()
            } else if let id = filters.board, id != "pinned", machine.queryIsEmpty, !c.filtersActive,
                      let board = store.boards.first(where: { $0.id == id }) {
                c.message = wording.emptyBoard(board.name)
                c.detail = wording.emptyBoardDetail()
            } else if !machine.queryIsEmpty || c.filtersActive || filters.stackId != nil {
                c.message = wording.noMatches()
                c.detail = wording.noMatchesDetail()
            } else {
                c.message = wording.empty()
                c.detail = wording.emptyDetail()
            }
        }
        return c
    }

    private static func megabytes(_ bytes: Int) -> Int { max(1, Int((Double(bytes) / 1_048_576).rounded())) }

    // MARK: Filters

    public func filterKind(_ kind: ClipKind?, multi: Bool) {
        guard let kind else {
            filters.kinds = []
            machine.filtersChanged()
            return
        }
        filters.kinds.rightKitPick(kind, adding: multi)
        machine.filtersChanged()
    }

    public func filterApp(_ id: String) {
        if filters.apps.contains(id) { filters.apps.remove(id) } else { filters.apps.insert(id) }
        machine.filtersChanged()
    }

    public func filterDate(_ id: String) {
        customDate = nil
        switch id {
        case "today": filters.date = .today
        case "yesterday": filters.date = .yesterday
        case "last7": filters.date = .last7
        case "last30": filters.date = .last30
        default: filters.date = .any
        }
        machine.filtersChanged()
    }

    public func openStack(at index: Int) {
        guard cards.indices.contains(index), let stack = cards[index].item.meta.stackId else { return }
        filters.stackId = stack
        rebuild(keepSelection: false)
    }

    // MARK: Machine host

    public var stripIsOpen: Bool { surface?.stripIsOpen ?? false }

    public var stripIsComposing: Bool { surface?.stripIsComposing ?? false }

    public var stripCardCount: Int { cards.count }

    public var stripHasSelection: Bool { selectedItem != nil }

    public var stripTabIDs: [String] { tabs.map(\.id).filter { $0 != "new" } }

    public var stripCurrentTab: String { filters.board ?? "history" }

    public var stripFiltersActive: Bool { !filters.isEmpty || customDate != nil }

    public var stripBadColourLine: String { wording.badColour() }

    public func stripPublish() { surface?.stripPublish() }

    public func stripRebuild(keepSelection: Bool) { rebuild(keepSelection: keepSelection) }

    public func stripClose() { surface?.stripClose() }

    public func stripAnnounceSelection() { surface?.stripAnnounce(selectedCardSpoken()) }

    public func stripAnnounceTab(_ id: String) {
        surface?.stripAnnounce(wording.showingTab(tabs.first { $0.id == id }?.title ?? id))
    }

    public func stripShowPreview() { surface?.stripShowPreview() }

    public func stripHidePreview() { surface?.stripHidePreview() }

    public func stripFocusSearchInput() { surface?.stripFocusSearchInput() }

    public func stripShowTab(_ id: String) {
        filters.board = id == "history" ? nil : id
        filters.stackId = nil
        sessionBoard = filters.board
    }

    public func stripResetFilters() {
        let board = filters.board
        filters = ClipFilters()
        filters.board = board
        customDate = nil
    }

    public func stripFilterPanel() -> ClipFilterPanel {
        var panel = ClipFilterPanel()
        panel.kinds = filters.kinds
        panel.apps = store.apps()
        panel.selectedApps = filters.apps
        switch filters.date {
        case .any: panel.date = customDate == nil ? "any" : "range"
        case .today: panel.date = "today"
        case .yesterday: panel.date = "yesterday"
        case .last7: panel.date = "last7"
        case .last30: panel.date = "last30"
        case .range: panel.date = "range"
        }
        return panel
    }

    public func stripPaste(at position: Int, plain: Bool) { pasteCard(at: position, plain: plain) }

    public func stripCopy() { copySelected() }

    public func stripDeleteSelected() { deleteSelected() }

    public func stripTogglePin() { togglePin() }

    public func stripUndo() { undoDelete() }

    public func stripReorderBoard(_ id: String, by delta: Int) {
        guard store.boards.contains(where: { $0.id == id }) else { return }
        store.moveBoard(id, by: delta)
        rebuild(keepSelection: true)
    }

    public func stripReorderSelected(by delta: Int) {
        guard let board = filters.board, board != "pinned", let item = selectedItem else { return }
        store.moveItem(item.id, inBoard: board, by: delta)
        rebuild(keepSelection: true)
        select(itemID: item.id)
    }

    // MARK: Card actions

    public func togglePin() {
        guard let item = selectedItem else { return }
        store.setPinned(item.id, !item.pinned)
        rebuild(keepSelection: true)
    }

    public func copySelected() {
        guard let item = selectedItem else { return }
        guard store.write(item, plain: false) else {
            machine.showFlash(wording.unreadableItem(), alert: true, seconds: 4)
            return
        }
        store.markUsed(item.id)
        surface?.stripClose()
    }

    public func deleteSelected() {
        guard let card = selectedCard else { return }
        if card.stackCount > 1 {
            machine.ask(wording.confirmDeleteStack(card.stackCount)) { [weak self] in
                self?.delete(ids: card.stackMembers)
            }
            return
        }
        delete(ids: [card.item.id])
    }

    private func delete(ids: [String]) {
        guard let token = store.delete(ids) else { return }
        undo = token
        machine.showFlash(wording.deleted(), alert: false, seconds: 6) { [weak self] in
            self?.undo = nil
        }
        rebuild(keepSelection: true)
    }

    private func undoDelete() {
        guard let token = undo else { return }
        undo = nil
        store.undoDelete(token)
        machine.clearFlash()
        rebuild(keepSelection: true)
    }

    public func selectedCardSpoken() -> String {
        guard let card = selectedCard else { return "" }
        return wording.spokenCard(card, machine.selected + 1, results.count)
    }

    public func pasteCard(at index: Int, plain: Bool) {
        guard cards.indices.contains(index) else { return }
        let card = cards[index]
        if card.stackCount > 1 {
            openStack(at: index)
            return
        }
        paste(card.item, plain: plain)
    }

    @discardableResult
    private func paste(_ item: ClipItem, plain: Bool) -> Bool {
        let effectivePlain = settings.plainDefault ? !plain : plain
        let restoring = settings.restoreAfterPaste && pastes
        let saved = restoring ? RightKitPasteboardRestore.snapshot() : nil
        guard store.write(item, plain: effectivePlain && item.kind != .image) else {
            machine.showFlash(wording.unreadableItem(), alert: true, seconds: 4)
            return false
        }
        let written = NSPasteboard.general.changeCount
        store.markUsed(item.id)
        surface?.stripClose()
        guard pastes else { return true }
        let store = store
        surface?.stripSendPaste(restore: {
            if let saved {
                RightKitPasteboardRestore.restore(saved, ifChangeCount: written) { [weak store] in
                    store?.noteOwnWrite()
                }
            }
        })
        return true
    }

    public var isOnNamedBoard: Bool { filters.board != nil && filters.board != "pinned" }

    public func toggleBoard(item id: String, board: String) {
        store.toggleBoard(item: id, board: board)
        rebuild(keepSelection: true)
    }

    public func removeFromCurrentBoard(item id: String) {
        guard let board = filters.board else { return }
        toggleBoard(item: id, board: board)
    }

    public func setLane(_ id: String, screenshot: Bool) {
        store.setLane(id, screenshot: screenshot)
        rebuild(keepSelection: true)
    }

    public func open(_ item: ClipItem) {
        switch item.kind {
        case .link:
            if let text = store.text(for: item), let url = URL(string: text.trimmingCharacters(in: .whitespacesAndNewlines)) {
                NSWorkspace.shared.open(url)
            }
        case .file:
            let urls = store.files(for: item).map { URL(fileURLWithPath: $0) }
                .filter { FileManager.default.fileExists(atPath: $0.path) }
            if !urls.isEmpty { NSWorkspace.shared.activateFileViewerSelecting(urls) }
        default:
            break
        }
        surface?.stripClose()
    }

    // MARK: Boards

    public func beginRename(_ id: String) {
        guard let board = store.boards.first(where: { $0.id == id }) else { return }
        machine.beginRename(id, current: board.name)
    }

    public func beginColour(_ id: String) {
        guard let board = store.boards.first(where: { $0.id == id }) else { return }
        machine.beginColour(id, current: board.colour)
    }

    public func confirmDeleteBoard(_ id: String) {
        guard let board = store.boards.first(where: { $0.id == id }) else { return }
        let count = store.items.filter { $0.boards.contains(id) }.count
        let message = count == 0
            ? wording.confirmDeleteEmptyBoard(board.name)
            : wording.confirmDeleteBoard(board.name, count)
        machine.ask(message) { [weak self] in
            guard let self else { return }
            self.store.deleteBoard(id)
            if self.filters.board == id { self.filters.board = nil; self.sessionBoard = nil }
            self.rebuild(keepSelection: false)
        }
    }

    public func stripRenameBoard(_ id: String, to name: String) -> String? {
        if case .failure(let error) = store.renameBoard(id, to: name) { return wording.boardError(error) }
        return nil
    }

    public func stripCreateBoard(name: String, adding item: String?) -> String? {
        switch store.createBoard(name: name, colour: nil) {
        case .failure(let error):
            return wording.boardError(error)
        case .success(let board):
            if let item { store.toggleBoard(item: item, board: board.id) }
            return nil
        }
    }

    public func stripRecolourBoard(_ id: String, to hex: String) { store.recolourBoard(id, to: hex) }

    public func stripPickerRows(matching query: String) -> [RightKitBoardPicker.Row] {
        let item = selectedItem
        let needle = query.trimmingCharacters(in: .whitespaces)
        var rows = store.boards.sorted { $0.order < $1.order }
            .filter { needle.isEmpty || $0.name.range(of: needle, options: [.caseInsensitive, .diacriticInsensitive]) != nil }
            .map { RightKitBoardPicker.Row(id: $0.id, title: $0.name, colour: $0.colour,
                                           ticked: item?.boards.contains($0.id) == true) }
        if !needle.isEmpty, !store.boards.contains(where: { $0.name.caseInsensitiveCompare(needle) == .orderedSame }) {
            rows.append(RightKitBoardPicker.Row(id: "new", title: needle, colour: nil, ticked: false, isNew: true))
        }
        return rows
    }

    public func stripPick(_ row: RightKitBoardPicker.Row) -> String? {
        guard let item = selectedItem else { return nil }
        if row.isNew { return stripCreateBoard(name: row.title, adding: item.id) }
        store.toggleBoard(item: item.id, board: row.id)
        return nil
    }

    // MARK: Drops

    public func drop(item id: String, onTab tab: String) {
        switch tab {
        case "history": return
        case "pinned": store.setPinned(id, true)
        default:
            if store.item(id: id)?.boards.contains(tab) != true { store.toggleBoard(item: id, board: tab) }
        }
        rebuild(keepSelection: true)
    }

    public func dropBoard(_ id: String, before target: String) {
        let current = store.boards.sorted { $0.order < $1.order }.map(\.id)
        guard let to = current.firstIndex(of: target),
              let ids = RightKitListOrder.moving(id, to: to, in: current) else { return }
        store.reorderBoards(ids)
        rebuild(keepSelection: true)
    }

    public func dropItem(_ id: String, onCard index: Int) {
        guard let board = filters.board, board != "pinned",
              let ids = RightKitListOrder.moving(id, to: index, in: cards.map(\.id)) else { return }
        store.reorderItems(inBoard: board, ids)
        rebuild(keepSelection: true)
    }
}
#endif
