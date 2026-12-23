#if os(macOS)
import Foundation

public enum ClipBoardError: Error, Equatable, Sendable {
    case emptyName
    case nameTooLong
    case duplicate
    case tooMany
}

extension ClipBoard {
    public static let maxBoards = 20
    public static let maxItemsPerBoard = 1000
}

/// Board create, rename, recolour, order and membership rules. Pure: each rule returns the next state,
/// or nil or a failure when the change is refused. The caller decides what to persist.
public enum ClipBoardRules {
    private static let maxBoardName = 40

    public static func normalisedColour(_ text: String?) -> String? {
        guard let text, text.utf8.count == 7, text.hasPrefix("#"),
              text.dropFirst().utf8.allSatisfy({ ($0 >= 48 && $0 <= 57) || ($0 >= 65 && $0 <= 70) || ($0 >= 97 && $0 <= 102) })
        else { return nil }
        return text.uppercased()
    }

    public static func checkedName(_ name: String, excluding id: String?, boards: [ClipBoard]) -> Result<String, ClipBoardError> {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return .failure(.emptyName) }
        if trimmed.count > maxBoardName { return .failure(.nameTooLong) }
        let lowered = trimmed.lowercased()
        if boards.contains(where: { $0.id != id && $0.name.lowercased() == lowered }) { return .failure(.duplicate) }
        return .success(trimmed)
    }

    public static func newBoardID(boards: [ClipBoard]) -> String {
        let taken = Set(boards.map { $0.id })
        while true {
            let id = "b-" + String(format: "%04x", UInt32.random(in: 0...0xFFFF))
            if !taken.contains(id) { return id }
        }
    }

    public static func renumbered(_ list: [ClipBoard]) -> [ClipBoard] {
        var out = list
        for index in out.indices { out[index].order = index }
        return out
    }

    /// `palette` is the hex list the app offers; the first colour no board uses is taken when no colour is given.
    public static func createBoard(name: String, colour: String?, boards: [ClipBoard], palette: [String],
                                   now: Double) -> Result<ClipBoard, ClipBoardError> {
        guard boards.count < ClipBoard.maxBoards else { return .failure(.tooMany) }
        let clean: String
        switch checkedName(name, excluding: nil, boards: boards) {
        case .failure(let error): return .failure(error)
        case .success(let text): clean = text
        }
        let used = Set(boards.map { $0.colour.uppercased() })
        let fallback = palette.first { !used.contains($0) }
            ?? palette[boards.count % palette.count]
        let board = ClipBoard(
            id: newBoardID(boards: boards), name: clean, colour: normalisedColour(colour) ?? fallback,
            order: boards.count, itemOrder: [], createdAt: now)
        return .success(board)
    }

    public static func renamed(_ boards: [ClipBoard], id: String, to name: String) -> Result<[ClipBoard], ClipBoardError> {
        guard let index = boards.firstIndex(where: { $0.id == id }) else { return .success(boards) }
        switch checkedName(name, excluding: id, boards: boards) {
        case .failure(let error): return .failure(error)
        case .success(let clean):
            var next = boards
            next[index].name = clean
            return .success(next)
        }
    }

    public static func recoloured(_ boards: [ClipBoard], id: String, colour: String) -> [ClipBoard]? {
        guard let index = boards.firstIndex(where: { $0.id == id }),
              let hex = normalisedColour(colour) else { return nil }
        var next = boards
        next[index].colour = hex
        return next
    }

    public static func moved(_ boards: [ClipBoard], id: String, by delta: Int) -> [ClipBoard]? {
        guard let index = boards.firstIndex(where: { $0.id == id }) else { return nil }
        var next = boards
        let board = next.remove(at: index)
        next.insert(board, at: max(0, min(next.count, index + delta)))
        return renumbered(next)
    }

    public static func reordered(_ boards: [ClipBoard], ids: [String]) -> [ClipBoard] {
        var next: [ClipBoard] = []
        for id in ids where !next.contains(where: { $0.id == id }) {
            if let board = boards.first(where: { $0.id == id }) { next.append(board) }
        }
        let rest = boards.filter { board in !next.contains { $0.id == board.id } }
        next += rest
        return renumbered(next)
    }

    public static func deleting(board id: String, boards: [ClipBoard], items: [ClipItem]) -> (items: [ClipItem], boards: [ClipBoard]) {
        var nextItems = items
        for index in nextItems.indices where nextItems[index].boards.contains(id) {
            nextItems[index].boards.removeAll { $0 == id }
        }
        return (nextItems, renumbered(boards.filter { $0.id != id }))
    }

    /// Adds or removes one item from a board. Returns nil when either is missing or the board is full.
    public static func toggling(item id: String, board boardID: String, items: [ClipItem], boards: [ClipBoard])
        -> (items: [ClipItem], boards: [ClipBoard], isProtected: Bool)? {
        guard let itemIndex = items.firstIndex(where: { $0.id == id }),
              let boardIndex = boards.firstIndex(where: { $0.id == boardID }) else { return nil }
        var nextItems = items
        var nextBoards = boards
        if nextItems[itemIndex].boards.contains(boardID) {
            nextItems[itemIndex].boards.removeAll { $0 == boardID }
            nextBoards[boardIndex].itemOrder.removeAll { $0 == id }
        } else {
            guard nextBoards[boardIndex].itemOrder.count < ClipBoard.maxItemsPerBoard else { return nil }
            nextItems[itemIndex].boards.append(boardID)
            nextBoards[boardIndex].itemOrder.removeAll { $0 == id }
            nextBoards[boardIndex].itemOrder.insert(id, at: 0)
        }
        return (nextItems, nextBoards, nextItems[itemIndex].isProtected)
    }

    public static func movingItem(_ item: String, inBoard board: String, by delta: Int, boards: [ClipBoard]) -> [ClipBoard]? {
        guard let boardIndex = boards.firstIndex(where: { $0.id == board }),
              let place = boards[boardIndex].itemOrder.firstIndex(of: item) else { return nil }
        var next = boards
        var order = next[boardIndex].itemOrder
        order.remove(at: place)
        order.insert(item, at: max(0, min(order.count, place + delta)))
        next[boardIndex].itemOrder = order
        return next
    }

    public static func reorderingItems(inBoard board: String, _ ids: [String], boards: [ClipBoard]) -> [ClipBoard]? {
        guard let boardIndex = boards.firstIndex(where: { $0.id == board }) else { return nil }
        let current = boards[boardIndex].itemOrder
        let members = Set(current)
        var order: [String] = []
        var seen = Set<String>()
        for id in ids where members.contains(id) && seen.insert(id).inserted { order.append(id) }
        order += current.filter { !seen.contains($0) }
        var next = boards
        next[boardIndex].itemOrder = order
        return next
    }
}
#endif
