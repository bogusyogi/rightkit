#if os(macOS)
import AppKit
import Foundation
import RightKitLauncher

extension ClipHistoryEngine {
    public func text(for item: ClipItem) -> String? {
        ClipPayloads.text(configuration.disk, directory, item)
    }

    public func files(for item: ClipItem) -> [String] {
        ClipPayloads.files(configuration.disk, directory, item)
    }

    public func imageData(for item: ClipItem) -> Data? {
        ClipPayloads.imageData(configuration.disk, directory, item)
    }

    public func htmlData(for item: ClipItem) -> Data? {
        ClipPayloads.htmlData(configuration.disk, directory, item)
    }

    public func thumbnail(for item: ClipItem) -> NSImage? {
        guard item.kind == .image else { return nil }
        let key = item.id as NSString
        if let cached = thumbCache.object(forKey: key) { return cached }
        if let data = configuration.disk.seal.read(ClipDisk.thumbURL(directory, item.id)), let image = NSImage(data: data) {
            thumbCache.setObject(image, forKey: key)
            return image
        }
        rebuildThumbnail(item.id)
        return nil
    }

    private func rebuildThumbnail(_ id: String) {
        guard writable, thumbPending.insert(id).inserted else { return }
        let dir = directory
        let disk = configuration.disk
        io.async {
            var size: Int?
            if let png = disk.seal.read(ClipDisk.payloadURL(dir, id, "png")) {
                size = disk.writeThumbnail(png: png, id: id, dir: dir)
            }
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.thumbPending.remove(id)
                    if let size { self.thumbSizes[id] = size }
                    self.scheduleChange()
                }
            }
        }
    }

    public func fullImage(for item: ClipItem) -> NSImage? {
        guard item.kind == .image else { return nil }
        return configuration.disk.seal.read(ClipDisk.payloadURL(directory, item.id, "png")).flatMap { NSImage(data: $0) }
    }

    public func appColourHex(for app: ClipSourceApp?) -> String {
        guard let app else { return configuration.neutralColour }
        if let known = appColours[app.id] { return known }
        computeAppColour(app.id)
        return configuration.neutralColour
    }

    private func computeAppColour(_ id: String) {
        guard appColourPending.insert(id).inserted else { return }
        var icon: CGImage?
        if let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: id) {
            let picture = NSWorkspace.shared.icon(forFile: url.path)
            var rect = CGRect(x: 0, y: 0, width: 64, height: 64)
            icon = picture.cgImage(forProposedRect: &rect, context: nil, hints: nil)
        }
        let box = ClipImageBox(image: icon)
        let neutral = configuration.neutralColour
        io.async {
            let hex = box.image.map { ClipIconColour.dominant(of: $0, neutral: neutral) } ?? neutral
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.appColourPending.remove(id)
                    self.appColours[id] = hex
                    self.persistColours()
                    self.scheduleChange()
                }
            }
        }
    }

    // MARK: Pasteboard

    @discardableResult
    public func write(_ item: ClipItem, plain: Bool) -> Bool {
        guard let content = ClipPasteboardContent.content(for: item, plain: plain, disk: configuration.disk,
                                                          dir: directory) else { return false }
        guard RightKitPasteboardWriter.write(content, marks: [
            (type: configuration.sourceType, value: configuration.sourceApp.id),
            (type: configuration.ownType, value: "1"),
        ], to: configuration.pasteboard) else { return false }
        noteOwnWrite()
        return true
    }

    // MARK: Copy burst

    public func burstParts(for item: ClipItem) -> [[RightKitBurstPart]]? {
        ClipBurstParts.parts(for: item, disk: configuration.disk, dir: directory)
    }

    /// Feeds `burst` from the running history; `store` is nil while there is none.
    public static func connect(_ burst: RightKitCopyBurst, to store: @escaping @MainActor () -> ClipHistoryEngine?) {
        burst.isEnabled = {
            guard let store = store() else { return false }
            return store.engineSettings.enabled && store.engineSettings.copyBurst
        }
        burst.parts = { id in
            guard let store = store(), let item = store.item(id: id) else { return nil }
            return store.burstParts(for: item)
        }
        burst.onWrite = { store()?.noteOwnWrite() }
    }

    /// Whether a click with these modifiers picks a burst entry.
    public static func picksBurstEntry(modifiers: NSEvent.ModifierFlags, fnActsAsCommand: Bool) -> Bool {
        modifiers.contains(.command) || (fnActsAsCommand && modifiers.contains(.function))
    }

    // MARK: Search

    public nonisolated static func parse(query: String) -> ClipQuery {
        ClipSearch.parse(query: query)
    }

    public func search(_ query: String, filters: ClipFilters = ClipFilters(), limit: Int? = nil) -> [ClipItem] {
        ClipSearch.search(query, items: items, boards: boards, filters: filters, limit: limit)
    }

    public func apps() -> [ClipSourceApp] {
        ClipSearch.apps(items: items)
    }

    public func board(named name: String) -> ClipBoard? {
        ClipSearch.board(named: name, boards: boards)
    }

    // MARK: Boards

    @discardableResult
    public func createBoard(name: String, colour: String?) -> Result<ClipBoard, ClipBoardError> {
        guard writable else { return .failure(.tooMany) }
        let made = ClipBoardRules.createBoard(
            name: name, colour: colour, boards: boards, palette: configuration.boardPalette,
            now: Date().timeIntervalSince1970)
        if case .success(let board) = made { commit(boards: boards + [board]) }
        return made
    }

    @discardableResult
    public func renameBoard(_ id: String, to name: String) -> Result<Void, ClipBoardError> {
        guard writable, boards.contains(where: { $0.id == id }) else { return .success(()) }
        switch ClipBoardRules.renamed(boards, id: id, to: name) {
        case .failure(let error): return .failure(error)
        case .success(let next):
            commit(boards: next)
            return .success(())
        }
    }

    public func recolourBoard(_ id: String, to colour: String) {
        guard let next = ClipBoardRules.recoloured(boards, id: id, colour: colour) else { return }
        commit(boards: next)
    }

    public func moveBoard(_ id: String, by delta: Int) {
        guard let next = ClipBoardRules.moved(boards, id: id, by: delta) else { return }
        commit(boards: next)
    }

    public func reorderBoards(_ ids: [String]) {
        commit(boards: ClipBoardRules.reordered(boards, ids: ids))
    }

    public func deleteBoard(_ id: String) {
        guard writable, boards.contains(where: { $0.id == id }) else { return }
        let next = ClipBoardRules.deleting(board: id, boards: boards, items: items)
        commit(items: next.items, boards: next.boards)
        retentionPass()
    }

    public func toggleBoard(item id: String, board boardID: String) {
        guard let next = ClipBoardRules.toggling(item: id, board: boardID, items: items, boards: boards) else { return }
        commit(items: next.items, boards: next.boards)
        if !next.isProtected { retentionPass() }
    }

    public func moveItem(_ item: String, inBoard board: String, by delta: Int) {
        guard let next = ClipBoardRules.movingItem(item, inBoard: board, by: delta, boards: boards) else { return }
        commit(boards: next)
    }

    public func reorderItems(inBoard board: String, _ ids: [String]) {
        guard let next = ClipBoardRules.reorderingItems(inBoard: board, ids, boards: boards) else { return }
        commit(boards: next)
    }
}

final class ClipImageBox: @unchecked Sendable {
    let image: CGImage?
    init(image: CGImage?) { self.image = image }
}
#endif
