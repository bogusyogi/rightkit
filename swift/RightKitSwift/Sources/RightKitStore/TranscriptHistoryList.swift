import Foundation

/// A row of the visible transcript history. A read-only row (mirrored from another device) is shown,
/// but can never be selected for deletion.
public protocol TranscriptHistoryItem {
    var id: UUID { get }
    var text: String { get }
    var isReadOnly: Bool { get }
}

/// Search, selection and baseline rules over a newest-first history.
public enum TranscriptHistoryList {
    /// Case- and diacritic-insensitive search. A blank query returns every row.
    public static func matching<Item: TranscriptHistoryItem>(_ items: [Item], query: String) -> [Item] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return items }
        return items.filter { $0.text.range(of: needle, options: [.caseInsensitive, .diacriticInsensitive]) != nil }
    }

    /// The search, limited to the devices the user has switched on.
    public static func matching(
        _ rows: [TranscriptRow], query: String, sources: Set<TranscriptDeviceSource>
    ) -> [TranscriptRow] {
        matching(rows, query: query).filter { sources.contains($0.source) }
    }

    public static func writable<Item: TranscriptHistoryItem>(_ items: [Item]) -> [Item] {
        items.filter { !$0.isReadOnly }
    }

    public static func deletableIDs<Item: TranscriptHistoryItem>(_ items: [Item]) -> Set<UUID> {
        Set(writable(items).map(\.id))
    }

    public static func toggling(_ id: UUID, in selection: Set<UUID>) -> Set<UUID> {
        selection.symmetricDifference([id])
    }

    public static func allSelected(_ visible: Set<UUID>, in selection: Set<UUID>) -> Bool {
        !visible.isEmpty && visible.isSubset(of: selection)
    }

    /// "Select all" when some visible row is unselected, otherwise "Deselect all".
    public static func togglingAll(_ visible: Set<UUID>, in selection: Set<UUID>) -> Set<UUID> {
        allSelected(visible, in: selection) ? selection.subtracting(visible) : selection.union(visible)
    }

    /// The newest text that arrived after `baseline`; without a baseline, the newest text.
    public static func newestText<Item: TranscriptHistoryItem>(in items: [Item], after baseline: UUID?) -> String {
        guard let baseline else { return items.first?.text ?? "" }
        return items.prefix { $0.id != baseline }.first?.text ?? ""
    }
}

/// Tells a new transcript apart from an edit, a deletion or older history being loaded, so that it is
/// announced once.
public struct NewTranscriptWatch: Equatable, Sendable {
    private var newestDate: Date
    private var newestID: UUID?

    /// Rows made at or before `since` are history.
    public init(since: Date = Date()) {
        newestDate = since
    }

    /// `rows` is newest first. True when its first row is another transcript than the last one reported,
    /// made after every one seen before.
    public mutating func arrived(in rows: [TranscriptRow]) -> Bool {
        guard let newest = rows.first, newest.createdAt > newestDate else { return false }
        newestDate = newest.createdAt
        // A reload can date the same transcript later than the row shown when it was saved.
        guard newest.id != newestID else { return false }
        newestID = newest.id
        return true
    }
}

/// A deletion the user has asked for and not yet confirmed. The host shows the confirmation.
public enum TranscriptDeletionRequest: Identifiable, Equatable, Sendable {
    case all(ids: Set<UUID>)
    case selected(ids: Set<UUID>)
    case single(id: UUID)

    public var ids: Set<UUID> {
        switch self {
        case let .all(ids), let .selected(ids): return ids
        case let .single(id): return [id]
        }
    }

    public var count: Int { ids.count }

    public var id: String {
        let kind: String
        switch self {
        case .all: kind = "all"
        case .selected: kind = "selected"
        case .single: kind = "single"
        }
        return "\(kind)-\(ids.map(\.uuidString).sorted().joined(separator: ","))"
    }
}

/// History selection mode: whether rows are being picked, and which.
public struct TranscriptSelection: Equatable, Sendable {
    public private(set) var isSelecting = false
    public private(set) var ids: Set<UUID> = []

    public init() {}

    /// The Select / Cancel button.
    public mutating func toggleMode() {
        if isSelecting { clear() } else { isSelecting = true }
    }

    /// Leaves selection mode: cancel, a changed source filter, a finished export or a deletion.
    public mutating func clear() {
        ids.removeAll()
        isSelecting = false
    }

    /// The filter over the rows moved, so nothing picked under the old one stays picked.
    public mutating func filterChanged<Filter: Equatable>(from old: Filter, to new: Filter) {
        if old != new { clear() }
    }

    /// A confirmed deletion. A request with no rows does nothing; otherwise `perform` gets the rows and
    /// the request's trace source, then selection mode ends.
    public mutating func delete(_ request: TranscriptDeletionRequest, perform: (Set<UUID>, String) -> Void) {
        guard !request.ids.isEmpty else { return }
        perform(request.ids, request.traceSource)
        clear()
    }

    /// A tap on a row. Nothing happens outside selection mode or on a read-only row.
    public mutating func tap<Item: TranscriptHistoryItem>(_ item: Item) {
        guard isSelecting, !item.isReadOnly else { return }
        ids = TranscriptHistoryList.toggling(item.id, in: ids)
    }

    public func allSelected(_ visible: Set<UUID>) -> Bool {
        TranscriptHistoryList.allSelected(visible, in: ids)
    }

    public mutating func toggleAll(_ visible: Set<UUID>) {
        ids = TranscriptHistoryList.togglingAll(visible, in: ids)
    }

    /// The picked rows that may be deleted.
    public func deletableIDs<Item: TranscriptHistoryItem>(in items: [Item]) -> Set<UUID> {
        ids.intersection(TranscriptHistoryList.deletableIDs(items))
    }
}
