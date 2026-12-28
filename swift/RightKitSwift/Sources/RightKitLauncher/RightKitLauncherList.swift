#if os(macOS)
import Foundation

public protocol RightKitLauncherRow: Identifiable where ID == String {
    /// An action row, which Tab steps between.
    var isAction: Bool { get }
    /// Whether two rows draw and act the same, so a fresh copy need not replace the shown one.
    func drawsSame(as other: Self) -> Bool
}

/// The rows of a launcher list, the selection, and the one block of rows that arrives later.
public struct RightKitLauncherList<Row: RightKitLauncherRow> {
    public private(set) var items: [Row] = [] { didSet { revision &+= 1 } }
    public var selected = 0
    public private(set) var revision = 0
    private var tabOrigin: String?
    private var blockStart = 0
    private var blockCount = 0
    private var holdsBlock = false

    public init() {}

    public var selectedRow: Row? { items.indices.contains(selected) ? items[selected] : nil }

    public func row(at position: Int) -> Row? { items.indices.contains(position) ? items[position] : nil }

    /// Forgets where the late block goes, so a late result no longer touches the list.
    public mutating func dropBlock() {
        blockStart = 0
        blockCount = 0
        holdsBlock = false
    }

    public mutating func show(_ rows: [Row]) {
        dropBlock()
        items = rows
        clamp()
    }

    /// As `show`, but leaves the shown rows in place when the fresh ones draw the same.
    public mutating func showIfChanged(_ rows: [Row]) {
        dropBlock()
        if !drawsSame(rows) { items = rows }
        clamp()
    }

    public mutating func show(head: [Row], block: [Row], tail: [Row]) {
        blockStart = head.count
        blockCount = block.count
        holdsBlock = true
        items = head + block + tail
        clamp()
    }

    /// Swaps the late block for `rows` and keeps the selected row selected.
    public mutating func replaceBlock(_ rows: [Row]) {
        guard holdsBlock, blockStart + blockCount <= items.count else { return }
        let before = selectedRow?.id
        var next = items
        next.replaceSubrange(blockStart..<(blockStart + blockCount), with: rows)
        blockCount = rows.count
        items = next
        if !select(id: before) { clamp() }
    }

    /// Adds rows that arrive after the list was shown, below everything else.
    public mutating func append(_ rows: [Row]) {
        guard !rows.isEmpty else { return }
        items += rows
    }

    @discardableResult
    public mutating func select(id: String?) -> Bool {
        guard let id, let position = items.firstIndex(where: { $0.id == id }) else { return false }
        selected = position
        return true
    }

    public mutating func clamp() {
        let bounded = min(max(selected, 0), max(items.count - 1, 0))
        if bounded != selected { selected = bounded }
    }

    public mutating func move(_ delta: Int) {
        guard !items.isEmpty else { return }
        selected = (selected + delta + items.count) % items.count
    }

    public var actionPositions: [Int] { items.indices.filter { items[$0].isAction } }

    public var tabTarget: Int? {
        let actions = actionPositions
        guard !actions.isEmpty else { return nil }
        guard let at = actions.firstIndex(of: selected) else { return actions[0] }
        return actions[(at + 1) % actions.count]
    }

    /// Tab goes to the next action row; Shift Tab goes back to the row Tab left.
    public mutating func tab(reverse: Bool) -> Bool {
        guard let target = tabTarget else { return false }
        let onAction = selectedRow?.isAction == true
        if reverse {
            if onAction {
                if let origin = tabOrigin, let position = items.firstIndex(where: { $0.id == origin && !$0.isAction }) {
                    selected = position
                } else {
                    selected = 0
                }
            }
            return true
        }
        if !onAction, let row = selectedRow { tabOrigin = row.id }
        selected = target
        return true
    }

    private func drawsSame(_ rows: [Row]) -> Bool {
        guard rows.count == items.count else { return false }
        return zip(rows, items).allSatisfy { $0.drawsSame(as: $1) }
    }
}
#endif
