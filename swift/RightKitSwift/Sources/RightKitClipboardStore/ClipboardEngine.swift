#if os(macOS)
import AppKit
import Foundation
import Observation
import RightKitLauncher

/// What the host fixes for a ``ClipHistoryEngine``: where history lives, how it is sealed, the marks
/// that tell its own writes apart, and its colours.
public struct ClipEngineConfiguration {
    public var directory: @MainActor () -> URL
    public var disk: ClipDisk
    public var queueLabel: String
    public var writer: String
    public var ownType: NSPasteboard.PasteboardType
    public var sourceType: NSPasteboard.PasteboardType
    public var sourceApp: ClipSourceApp
    public var boardPalette: [String]
    public var neutralColour: String
    public var undoSeconds: TimeInterval
    /// The pasteboard that is watched and written.
    public var pasteboard: NSPasteboard

    public init(directory: @escaping @MainActor () -> URL, disk: ClipDisk, queueLabel: String, writer: String,
                ownType: NSPasteboard.PasteboardType, sourceType: NSPasteboard.PasteboardType,
                sourceApp: ClipSourceApp, boardPalette: [String], neutralColour: String,
                undoSeconds: TimeInterval = 6, pasteboard: NSPasteboard = .general) {
        self.directory = directory
        self.disk = disk
        self.queueLabel = queueLabel
        self.writer = writer
        self.ownType = ownType
        self.sourceType = sourceType
        self.sourceApp = sourceApp
        self.boardPalette = boardPalette
        self.neutralColour = neutralColour
        self.undoSeconds = undoSeconds
        self.pasteboard = pasteboard
    }
}

/// The clipboard history of a running Mac app: watching, capture, storage, undo, clearing and retention.
@MainActor
@Observable
open class ClipHistoryEngine {
    let configuration: ClipEngineConfiguration
    private let burst: @MainActor () -> RightKitCopyBurst?

    public init(configuration: ClipEngineConfiguration, burst: @escaping @MainActor () -> RightKitCopyBurst?) {
        self.configuration = configuration
        self.burst = burst
        watcher = RightKitPasteboardWatcher(interval: 0.4, idleInterval: 2, idleAfter: 20,
                                            pasteboard: configuration.pasteboard)
        io = DispatchQueue(label: configuration.queueLabel, qos: .utility)
        sourceApps = RightKitPasteboardSource(sourceType: configuration.sourceType)
        watcher.isReady = { [weak self] in self.map { $0.isLoaded && $0.engineSettings.enabled } ?? false }
        watcher.isAccepting = { [weak self] in self.map { $0.writable && $0.loadState == .ok } ?? false }
        watcher.onChange = { [weak self] pasteboard in self?.capture(from: pasteboard) }
    }

    /// Every assignment applies the sealing choice and the actions the change calls for.
    public var engineSettings = ClipEngineSettings() {
        didSet {
            configuration.disk.seal.setEnabled(engineSettings.encrypt)
            settingsDidChange(from: oldValue)
        }
    }

    public private(set) var items: [ClipItem] = []
    public private(set) var boards: [ClipBoard] = []
    public private(set) var loadState: ClipLoadState = .ok
    public private(set) var protectedOverCapBytes: Int? = nil

    @ObservationIgnored public var onChange: (() -> Void)?

    public var count: Int { items.count }

    public var totalBytes: Int {
        items.reduce(thumbSizes.values.reduce(0, +)) { $0 + $1.size }
    }

    @ObservationIgnored let io: DispatchQueue
    @ObservationIgnored var writable = false
    @ObservationIgnored private(set) var isLoaded = false
    @ObservationIgnored private var loadStarted = false
    @ObservationIgnored private var lockFD: Int32 = -1
    var thumbSizes: [String: Int] = [:]
    @ObservationIgnored var thumbPending: Set<String> = []
    @ObservationIgnored let thumbCache: NSCache<NSString, NSImage> = {
        let cache = NSCache<NSString, NSImage>()
        cache.countLimit = 64
        return cache
    }()
    var appColours: [String: String] = [:]
    @ObservationIgnored var appColourPending: Set<String> = []
    @ObservationIgnored private let pendingIndex = ClipPending<[ClipItem]>()
    @ObservationIgnored private let pendingBoards = ClipPending<[ClipBoard]>()
    @ObservationIgnored private let watcher: RightKitPasteboardWatcher
    @ObservationIgnored private var retentionTimer: Timer? = nil
    @ObservationIgnored private var changePending = false
    @ObservationIgnored private var epoch = 0
    @ObservationIgnored private var inflight: Set<String> = []
    @ObservationIgnored private var duplicates = ClipDuplicateGate()
    @ObservationIgnored private let sourceApps: RightKitPasteboardSource
    @ObservationIgnored private var retentionRunning = false
    @ObservationIgnored private var retentionAgain = false

    public var directory: URL { configuration.directory() }

    private func settingsDidChange(from old: ClipEngineSettings) {
        let change = ClipSettingsChange(from: old, to: engineSettings)
        if change.endBurst { burst()?.end(leaveNewest: false) }
        if change.start { start() }
        if change.stop { stop() }
        if change.retention { retentionPass() }
    }

    private func start() {
        kickLoad()
        watcher.start()
        retentionTimer?.invalidate()
        let hourly = Timer(timeInterval: 3600, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.retentionPass() }
        }
        RunLoop.main.add(hourly, forMode: .common)
        retentionTimer = hourly
        if isLoaded { retentionPass() }
    }

    private func stop() {
        watcher.stop()
        retentionTimer?.invalidate()
        retentionTimer = nil
    }

    public func noteOwnWrite() {
        watcher.noteOwnWrite()
    }

    private func kickLoad() {
        guard !loadStarted else { return }
        loadStarted = true
        let dir = directory
        let writer = configuration.writer
        let disk = configuration.disk
        io.async {
            let result = disk.load(dir: dir, writer: writer)
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated { self?.applyLoad(result) }
            }
        }
    }

    private func applyLoad(_ result: ClipLoaded) {
        items = result.items
        boards = result.boards
        loadState = result.state
        lockFD = result.lockFD
        thumbSizes = result.thumbSizes
        appColours = result.appColours
        writable = result.state == .ok
        isLoaded = true
        updateProtectedFigure()
        scheduleChange()
        if engineSettings.enabled, writable { retentionPass() }
    }

    func persistIndex() {
        guard writable else { return }
        pendingIndex.set(items)
        let box = pendingIndex
        let dir = directory
        let writer = configuration.writer
        let disk = configuration.disk
        io.async {
            if let snapshot = box.take() { disk.writeIndex(snapshot, writer: writer, dir: dir) }
        }
    }

    func persistBoards() {
        guard writable else { return }
        pendingBoards.set(boards)
        let box = pendingBoards
        let dir = directory
        let disk = configuration.disk
        io.async {
            if let snapshot = box.take() { disk.writeBoards(snapshot, dir: dir) }
        }
    }

    func persistColours() {
        guard writable else { return }
        let snapshot = appColours
        let dir = directory
        let disk = configuration.disk
        io.async { disk.writeColours(snapshot, dir: dir) }
    }

    func commit(items newItems: [ClipItem]? = nil, boards newBoards: [ClipBoard]? = nil) {
        guard writable else { return }
        if let newItems {
            items = newItems
            persistIndex()
            updateProtectedFigure()
        }
        if let newBoards {
            boards = newBoards
            persistBoards()
        }
        scheduleChange()
    }

    func scheduleChange() {
        guard !changePending else { return }
        changePending = true
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.changePending = false
                self.onChange?()
            }
        }
    }

    private func updateProtectedFigure() {
        protectedOverCapBytes = ClipHistory.protectedOverCap(items: items, thumbSizes: thumbSizes, maxMB: engineSettings.maxMB)
    }

    private func capture(from pasteboard: NSPasteboard) {
        let types = Set((pasteboard.types ?? []).map { $0.rawValue })
        guard let kind = ClipCaptureRules.kind(types: types, settings: engineSettings, ownType: configuration.ownType.rawValue)
        else { return }
        let hasHTML = types.contains("public.html")
        let hasRTF = types.contains("public.rtf")

        let source = sourceApp(of: pasteboard, types: types)
        if let source, engineSettings.excludedApps.contains(source.id) { return }

        var input = ClipCaptureInput(kind: kind, at: Date().timeIntervalSince1970)
        input.source = source
        input.secretFilter = engineSettings.secretFilter
        switch kind {
        case .file:
            let urls = pasteboard.readObjects(
                forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
            input.paths = urls.map { $0.path }
            guard !input.paths.isEmpty else { return }
        case .image:
            if let png = pasteboard.data(forType: .png) {
                input.image = png
            } else if let tiff = pasteboard.data(forType: .tiff) {
                input.image = tiff
                input.imageIsTIFF = true
            }
            guard input.image != nil else { return }
        case .rich:
            input.text = pasteboard.string(forType: .string)
            if hasHTML { input.html = pasteboard.data(forType: .html) }
            if hasRTF { input.rtf = pasteboard.data(forType: .rtf) }
        default:
            input.text = pasteboard.string(forType: .string)
        }
        dispatch(input)
    }

    public func noteScreenshot(_ image: NSImage) {
        guard engineSettings.enabled, isLoaded, writable, loadState == .ok,
              engineSettings.captureImages else { return }
        let pasteboard = configuration.pasteboard
        noteOwnWrite()
        var input = ClipCaptureInput(kind: .image, at: Date().timeIntervalSince1970)
        input.source = configuration.sourceApp
        input.forceScreenshot = true
        if let png = pasteboard.data(forType: .png) {
            input.image = png
        } else if let tiff = pasteboard.data(forType: .tiff) ?? image.tiffRepresentation {
            input.image = tiff
            input.imageIsTIFF = true
        }
        guard input.image != nil else { return }
        dispatch(input)
    }

    private func dispatch(_ input: ClipCaptureInput) {
        io.async {
            let prepared = ClipCapture.prepare(input)
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated { self?.finishPrepare(prepared) }
            }
        }
    }

    private func finishPrepare(_ prepared: ClipPrepared?) {
        guard let prepared, writable, loadState == .ok, engineSettings.enabled else { return }
        guard duplicates.admit(prepared) else { return }
        if let index = items.firstIndex(where: { $0.digest == prepared.digest && $0.kind == prepared.kind }) {
            let item = ClipIngest.refresh(&items, at: index, with: prepared)
            persistIndex()
            scheduleChange()
            burst()?.noteCopy(id: item.id, at: prepared.at)
            return
        }
        let key = prepared.kind.rawValue + "|" + prepared.digest
        guard inflight.insert(key).inserted else { return }
        let id = UUID().uuidString.lowercased()
        let item = ClipIngest.newItem(prepared, id: id, items: &items, appID: configuration.sourceApp.id)
        let startEpoch = epoch
        let dir = directory
        let disk = configuration.disk
        io.async {
            let thumb = disk.writePayload(prepared, id: id, dir: dir)
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated {
                    self?.finishWrite(item, key: key, thumb: thumb, startEpoch: startEpoch)
                }
            }
        }
    }

    private func finishWrite(_ item: ClipItem, key: String, thumb: Int?, startEpoch: Int) {
        inflight.remove(key)
        guard let thumb else { return }
        guard startEpoch == epoch, writable, loadState == .ok else {
            let dir = directory
            let id = item.id
            io.async { ClipDisk.removePayload(id: id, dir: dir) }
            return
        }
        if thumb > 0 { thumbSizes[item.id] = thumb }
        items.insert(item, at: 0)
        persistIndex()
        updateProtectedFigure()
        scheduleChange()
        retentionPass()
        burst()?.noteCopy(id: item.id, at: item.createdAt)
    }

    private func sourceApp(of pasteboard: NSPasteboard, types: Set<String>) -> ClipSourceApp? {
        sourceApps.app(of: pasteboard, types: types).map { ClipSourceApp(id: $0.id, name: $0.name) }
    }

    public func item(id: String) -> ClipItem? {
        items.first { $0.id == id }
    }

    public func markUsed(_ id: String) {
        guard let next = ClipHistory.markedUsed(items, id: id, now: Date().timeIntervalSince1970) else { return }
        commit(items: next)
    }

    public func setPinned(_ id: String, _ pinned: Bool) {
        guard let next = ClipHistory.pinned(items, id: id, pinned) else { return }
        commit(items: next)
        if !pinned { retentionPass() }
    }

    public func setLane(_ id: String, screenshot: Bool) {
        guard let next = ClipHistory.laned(items, id: id, screenshot: screenshot) else { return }
        commit(items: next)
        retentionPass()
    }

    public func delete(_ ids: [String]) -> ClipUndo? {
        guard writable, let plan = ClipHistory.removal(ids: ids, items: items, boards: boards) else { return nil }
        let undo = ClipUndo(items: plan.removed, boardPositions: plan.positions)
        for item in plan.removed { thumbSizes[item.id] = nil; thumbCache.removeObject(forKey: item.id as NSString) }
        commit(items: plan.remaining, boards: plan.boards)
        let dir = directory
        let disk = configuration.disk
        let removedIDs = plan.removed.map { $0.id }
        io.async { disk.stash(ids: removedIDs, dir: dir, undo: undo) }
        DispatchQueue.main.asyncAfter(deadline: .now() + configuration.undoSeconds) { [weak self] in
            MainActor.assumeIsolated { self?.expire(undo) }
        }
        return undo
    }

    public func undoDelete(_ undo: ClipUndo) {
        guard writable, undo.finish() else { return }
        let startEpoch = epoch
        let restoreOnMain: @Sendable () -> Void = { [weak self] in
            MainActor.assumeIsolated { self?.finishUndo(undo, startEpoch: startEpoch) }
        }
        let dir = directory
        let disk = configuration.disk
        io.async {
            disk.restore(undo, dir: dir)
            DispatchQueue.main.async(execute: restoreOnMain)
        }
    }

    private func finishUndo(_ undo: ClipUndo, startEpoch: Int) {
        guard startEpoch == epoch, writable else {
            discardUndo(undo)
            return
        }
        let restored = ClipHistory.restoring(undo, items: items, boards: boards)
        commit(items: restored.items, boards: restored.boards)
        undo.drop()
    }

    private func expire(_ undo: ClipUndo) {
        guard undo.finish() else { return }
        discardUndo(undo)
    }

    private func discardUndo(_ undo: ClipUndo) {
        io.async { ClipDisk.discard(undo) }
    }

    public func clearAll() {
        guard writable else { return }
        epoch += 1
        thumbSizes = [:]
        thumbCache.removeAllObjects()
        var emptied = boards
        for board in emptied.indices { emptied[board].itemOrder = [] }
        commit(items: [], boards: emptied)
        let dir = directory
        io.async { ClipDisk.removeEverything(dir: dir) }
    }

    public func clearCount(_ scope: ClipClearScope, now: Double = Date().timeIntervalSince1970) -> Int {
        guard let window = ClipHistory.clearWindow(scope, now: now) else { return items.count }
        return ClipHistory.windowIDs(items, since: window.since, newer: window.newer).count
    }

    @discardableResult
    public func clearScope(_ scope: ClipClearScope, now: Double = Date().timeIntervalSince1970) -> Int {
        guard let window = ClipHistory.clearWindow(scope, now: now) else {
            let count = items.count
            clearAll()
            return count
        }
        let ids = ClipHistory.windowIDs(items, since: window.since, newer: window.newer)
        guard !ids.isEmpty else { return 0 }
        _ = delete(ids)
        return ids.count
    }

    public func retentionPass() {
        guard engineSettings.enabled, writable else { return }
        guard !retentionRunning else {
            retentionAgain = true
            return
        }
        retentionRunning = true
        let snapshot = items
        let thumbs = thumbSizes
        let current = engineSettings
        let now = Date().timeIntervalSince1970
        io.async {
            let plan = ClipRetention.plan(items: snapshot, thumbs: thumbs, settings: current, now: now)
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated { self?.applyRetention(plan) }
            }
        }
    }

    private func applyRetention(_ plan: ClipRetention.Plan) {
        retentionRunning = false
        let gone = items.filter { plan.evict.contains($0.id) && !$0.isProtected }.map { $0.id }
        if !gone.isEmpty {
            let drop = Set(gone)
            for id in gone { thumbSizes[id] = nil; thumbCache.removeObject(forKey: id as NSString) }
            commit(items: items.filter { !drop.contains($0.id) })
            let dir = directory
            io.async { for id in gone { ClipDisk.removePayload(id: id, dir: dir) } }
        }
        protectedOverCapBytes = plan.protectedOverCap
        if gone.isEmpty { scheduleChange() }
        if retentionAgain {
            retentionAgain = false
            retentionPass()
        }
    }
}
#endif
