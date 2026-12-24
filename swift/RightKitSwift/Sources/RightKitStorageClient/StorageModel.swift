import Foundation
import Observation
import RightKitEngineClient

/// The host's feature switches. A nil field means the host has not set it.
public struct StorageSwitches: Sendable {
    public let autoScan: Bool?
    public let mediaCompression: Bool?
    public let storageScan: Bool?
    public let duplicateFinder: Bool?

    /// Reads the host's notch state JSON; nil when it cannot be decoded.
    public init?(notchState data: Data) {
        struct Envelope: Decodable {
            struct Settings: Decodable {
                let hubAutoScan: Bool?
                let mediaCompression: Bool?
                let storageScan: Bool?
                let duplicateFinder: Bool?
            }
            let settings: Settings?
        }
        guard let envelope = try? JSONDecoder().decode(Envelope.self, from: data) else { return nil }
        self.init(
            autoScan: envelope.settings?.hubAutoScan,
            mediaCompression: envelope.settings?.mediaCompression,
            storageScan: envelope.settings?.storageScan,
            duplicateFinder: envelope.settings?.duplicateFinder)
    }

    public init(autoScan: Bool?, mediaCompression: Bool?, storageScan: Bool?, duplicateFinder: Bool?) {
        self.autoScan = autoScan
        self.mediaCompression = mediaCompression
        self.storageScan = storageScan
        self.duplicateFinder = duplicateFinder
    }
}

/// What came of asking the host for a folder.
public enum StorageFolderChoice: Sendable {
    case chosen(String)
    case cancelled
    /// The host has no folder picker, so the model keeps a typed destination instead.
    case unsupported
}

/// The host's services. `switches` returns nil when they cannot be read.
public struct StorageModelHost: Sendable {
    public let switches: @Sendable () async -> StorageSwitches?
    public let writeClipboardText: @Sendable (String) async throws -> Void
    /// Takes the prompt and the folder to start in.
    public let chooseFolder: @Sendable (String, String?) async throws -> StorageFolderChoice
    /// Decodes image bytes ahead of the view, with a pixel limit; false when they cannot be shown.
    public let preloadImage: @Sendable (Data, Int) async -> Bool

    public init(
        switches: @escaping @Sendable () async -> StorageSwitches?,
        writeClipboardText: @escaping @Sendable (String) async throws -> Void,
        chooseFolder: @escaping @Sendable (String, String?) async throws -> StorageFolderChoice,
        preloadImage: @escaping @Sendable (Data, Int) async -> Bool
    ) {
        self.switches = switches
        self.writeClipboardText = writeClipboardText
        self.chooseFolder = chooseFolder
        self.preloadImage = preloadImage
    }
}

/// The words a host supplies. The models hold no user-facing copy of their own.
public struct StorageModelCopy: Sendable {
    public let compressed: @Sendable (StorageCompressOutcome) -> String
    public let previewUnreadable: String
    public let previewUnsupported: String
    /// Takes the error text.
    public let copyFailed: @Sendable (String) -> String
    /// Takes the name of the item being moved.
    public let chooseDestination: @Sendable (String) -> String
    /// Takes the bytes moved and the number of items skipped.
    public let movedToTrash: @Sendable (Int64, Int) -> String
    /// Takes the number of copies moved, their bytes and the number skipped.
    public let duplicatesMoved: @Sendable (Int, Int64, Int) -> String

    public init(
        compressed: @escaping @Sendable (StorageCompressOutcome) -> String,
        previewUnreadable: String,
        previewUnsupported: String,
        copyFailed: @escaping @Sendable (String) -> String,
        chooseDestination: @escaping @Sendable (String) -> String,
        movedToTrash: @escaping @Sendable (Int64, Int) -> String,
        duplicatesMoved: @escaping @Sendable (Int, Int64, Int) -> String
    ) {
        self.compressed = compressed
        self.previewUnreadable = previewUnreadable
        self.previewUnsupported = previewUnsupported
        self.copyFailed = copyFailed
        self.chooseDestination = chooseDestination
        self.movedToTrash = movedToTrash
        self.duplicatesMoved = duplicatesMoved
    }
}

@MainActor
@Observable
public final class StorageModel {
    public enum Pane: String, CaseIterable, Sendable {
        case findings, folders, changes, duplicates
    }

    public enum FilterMenu: Sendable { case kind, size, changed }

    public struct PendingTrash: Sendable {
        public let label: String
        public let items: [StorageFinding]
        public init(label: String, items: [StorageFinding]) {
            self.label = label
            self.items = items
        }
    }
    public struct ItemTrash: Sendable { public let row: StorageRow; public let id: StorageFileIdentity }
    public struct ItemMove: Sendable {
        public let row: StorageRow
        public let id: StorageFileIdentity
        public let destination: String
        public let target: String
    }
    public struct MoveDraft: Sendable { public let row: StorageRow; public let id: StorageFileIdentity; public var destination: String }
    public struct Undo: Sendable { public let id: String; public let text: String }
    public struct Inspection: Sendable { public let path: String; public let data: StorageInspect?; public let error: String? }
    public struct Preview: Sendable {
        public enum Phase: Sendable { case reading, ready(Data), failed(String) }
        public let path: String
        public let phase: Phase
    }

    public typealias Listing = StorageListing

    @ObservationIgnored private let engine: any EngineClient
    @ObservationIgnored private let host: StorageModelHost
    @ObservationIgnored private let copy: StorageModelCopy
    public let duplicates: StorageDuplicatesModel

    public private(set) var volumes: [StorageVolume] = []
    public private(set) var active = "/"
    public private(set) var folder: StorageFolder?
    public private(set) var access: String?
    public private(set) var results: [StorageRow]?
    public private(set) var query = ""
    public private(set) var growth: StorageGrowth?
    public private(set) var report: StorageCleanupReport?
    public private(set) var findingsError: String?
    public var showAll = false
    public var showNotes = false
    public private(set) var pane: Pane = .findings
    public private(set) var health: StorageHealthReport?
    public private(set) var healthError: String?
    public var healthOpen: String?
    public private(set) var openGroups: Set<String> = []
    public var pending: PendingTrash?
    public var itemTrash: ItemTrash?
    public var itemMove: ItemMove?
    public private(set) var moveDraft: MoveDraft?
    public private(set) var undo: Undo?
    public private(set) var busy = false
    public private(set) var scanning = false
    public private(set) var scanSeconds = 0
    public private(set) var opening = true
    public private(set) var findingsBusy = false
    public private(set) var error: String?
    public private(set) var selected: String?
    public private(set) var inspect: Inspection?
    public private(set) var preview: Preview?
    public private(set) var kindFilter: StorageKindFilter = .all
    public private(set) var minSize: Int64 = 0
    public private(set) var changedFilter: StorageChangedFilter = .any
    public var filterMenu: FilterMenu?
    public var volumeMenu = false
    public var rowMenu: String?
    public private(set) var searchUndated = 0
    public private(set) var ejecting: String?
    public private(set) var ejectError: String?
    public private(set) var autoScan = true
    public private(set) var scanOn = true
    public private(set) var duplicatesOn = true
    public private(set) var compressOn = false
    public var compressNote: String?

    @ObservationIgnored private var scanToken = 0
    @ObservationIgnored private var pickedPane = false
    @ObservationIgnored private var searchTask: Task<Void, Never>?
    @ObservationIgnored private var inspectTask: Task<Void, Never>?
    @ObservationIgnored private var previewTask: Task<Void, Never>?
    @ObservationIgnored private var lastDestination: String?
    private static var cachedReport: StorageCleanupReport?

    public init(engine: any EngineClient, host: StorageModelHost, copy: StorageModelCopy) {
        self.engine = engine
        self.host = host
        self.copy = copy
        self.duplicates = StorageDuplicatesModel(engine: engine, copy: copy)
        self.report = Self.cachedReport
    }

    private func ask<P: Encodable & Sendable, R: Decodable & Sendable>(
        _ method: String, _ params: P, as type: R.Type, timeout: Duration? = nil
    ) async throws -> R {
        try await engine.call(method, params, as: type, timeout: timeout)
    }

    private func askNothing<R: Decodable & Sendable>(_ method: String, as type: R.Type, timeout: Duration? = nil) async throws -> R {
        try await engine.call(method, EngineEmpty(), as: type, timeout: timeout)
    }

    private func send<P: Encodable & Sendable>(_ method: String, _ params: P, timeout: Duration? = nil) async throws {
        let body = try JSONEncoder().encode(params)
        _ = try await engine.call(method, params: body, timeout: timeout)
    }

    private func run(_ work: @MainActor () async throws -> Void) async {
        busy = true
        error = nil
        do {
            try await work()
        } catch {
            self.error = Self.describe(error)
        }
        busy = false
    }

    public func start(_ work: @escaping @MainActor () async throws -> Void) {
        Task { [self] in await run(work) }
    }

    private func readCompression() async {
        guard let switches = await host.switches() else {
            compressOn = false
            return
        }
        compressOn = switches.mediaCompression == true
    }

    public func compress(_ row: StorageRow) {
        compressNote = nil
        start { [self] in
            let done = try await ask("media_compress", StoragePathParams(path: row.path), as: StorageCompressOutcome.self, timeout: .seconds(7_500))
            compressNote = copy.compressed(done)
        }
    }

    public func canCompress(_ row: StorageRow) -> Bool {
        storageCanCompress(row, enabled: compressOn)
    }

    private func readScanSwitches() async {
        guard let switches = await host.switches() else {
            autoScan = true
            scanOn = true
            duplicatesOn = true
            return
        }
        autoScan = switches.autoScan != false
        scanOn = switches.storageScan != false
        duplicatesOn = switches.duplicateFinder != false
    }

    public func load() async {
        await readScanSwitches()
        volumes = (try? await askNothing("volumes", as: [StorageVolume].self)) ?? []
        let status = try? await askNothing("scan_status", as: StorageScanStatus.self)
        if let status, status.running {
            active = storageMountForFolder(root: status.running_root, volumes: volumes)
            opening = false
            await refreshHealth()
            await follow()
            return
        }
        let saved = (try? await askNothing("last_scan", as: StorageFolder?.self)) ?? nil
        opening = false
        if let saved {
            applyFolder(saved)
            let old = status?.live_refresh == false ? Self.isOld(saved.scanned_at) : Self.isStale(saved.scanned_at)
            if old && autoScan && scanOn && !onNetwork(saved.root) {
                let mount = mountFor(saved.root)
                Task { [self] in await scanVolume(mount) }
            }
            await loadCompanions(for: saved)
        } else if autoScan && scanOn {
            Task { [self] in await scanVolume("/") }
        }
        await refreshHealth()
    }

    public func healthLoop() async {
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(60))
            if Task.isCancelled { return }
            await refreshHealth()
        }
    }

    public func refreshHealth() async {
        let mounts = volumes.filter { !$0.disk_image && $0.kind == "local" }.map(\.mount_point)
        if mounts.isEmpty { return }
        do {
            health = try await ask("drive_health", StorageMountsParams(mounts: mounts), as: StorageHealthReport.self, timeout: .seconds(120))
            healthError = nil
        } catch {
            healthError = Self.describe(error)
        }
    }

    public func refreshVolumes() async {
        if let list = try? await askNothing("volumes", as: [StorageVolume].self) { volumes = list }
    }

    public func refreshAccess() async {
        if let value = try? await askNothing("fda_status", as: String.self) {
            access = value
        } else {
            access = "unknown"
        }
    }

    public func mountFor(_ root: String) -> String {
        volumes.first { !$0.isInternal && $0.mount_point == root }?.mount_point ?? "/"
    }

    public func onNetwork(_ path: String) -> Bool {
        storageIsOnNetwork(path, volumes: volumes)
    }

    private func isInternal(_ mount: String) -> Bool {
        guard let volume = volumes.first(where: { $0.mount_point == mount }) else { return true }
        return volume.isInternal
    }

    public var activeVolume: StorageVolume? {
        volumes.first { !$0.disk_image && $0.mount_point == active }
    }

    public var internalActive: Bool {
        volumes.first { $0.mount_point == active }?.isInternal ?? (active == "/")
    }

    public var volumeList: [StorageVolume] { volumes.filter { !$0.disk_image } }
    public var installers: [StorageVolume] { volumes.filter(\.disk_image) }

    private func applyFolder(_ f: StorageFolder) {
        active = storageMountForFolder(root: f.root, volumes: volumes)
        setFolder(f)
    }

    private func setFolder(_ f: StorageFolder) {
        folder = f
        selected = nil
        inspect = nil
        clearPreview()
        moveDraft = nil
        inspectTask?.cancel()
        scheduleSearch()
    }

    private func loadCompanions(for f: StorageFolder) async {
        let external = volumes.contains { !$0.isInternal && $0.mount_point == f.root }
        if external {
            growth = nil
        } else {
            growth = try? await askNothing("growth", as: StorageGrowth.self)
            await loadFindings()
        }
        await refreshAccess()
    }

    public func scanVolume(_ mount: String) async {
        scanToken += 1
        let token = scanToken
        active = mount
        query = ""
        scheduleSearch()
        error = nil
        scanning = true
        startTicker(token)
        do {
            let scanned = try await ask(
                "scan", StorageScanParams(path: isInternal(mount) ? nil : mount), as: StorageFolder.self, timeout: .seconds(3600)
            )
            guard token == scanToken else { return }
            applyFolder(scanned)
            scanning = false
            await loadCompanions(for: scanned)
        } catch {
            guard token == scanToken else { return }
            scanning = false
            let text = Self.describe(error)
            if !text.contains("cancelled") { self.error = text }
        }
    }

    public func rescan() {
        let mount = active
        Task { [self] in await scanVolume(mount) }
    }

    public func chooseVolume(_ mount: String) {
        volumeMenu = false
        if scanOn && volumes.first(where: { $0.mount_point == mount })?.isNetwork != true {
            Task { [self] in await scanVolume(mount) }
            return
        }
        scanToken += 1
        scanning = false
        active = mount
        folder = nil
        results = nil
        selected = nil
        inspect = nil
        clearPreview()
        query = ""
        searchTask?.cancel()
        searchUndated = 0
        error = nil
        guard !scanOn else { return }
        let token = scanToken
        Task { [self] in
            guard let saved = (try? await askNothing("last_scan", as: StorageFolder?.self)) ?? nil else { return }
            let savedMount = storageMountForFolder(root: saved.root, volumes: volumes)
            guard token == scanToken, savedMount == mount else { return }
            applyFolder(saved)
        }
    }

    private func follow() async {
        scanToken += 1
        let token = scanToken
        scanning = true
        startTicker(token)
        while true {
            try? await Task.sleep(for: .milliseconds(1500))
            if Task.isCancelled || token != scanToken { return }
            let status = try? await askNothing("scan_status", as: StorageScanStatus.self)
            if let status, !status.running { break }
        }
        let last = (try? await askNothing("last_scan", as: StorageFolder?.self)) ?? nil
        guard token == scanToken else { return }
        if let last {
            applyFolder(last)
            scanning = false
            await loadCompanions(for: last)
        } else {
            scanning = false
        }
    }

    private func startTicker(_ token: Int) {
        scanSeconds = 0
        Task { [self] in
            while scanning && token == scanToken {
                try? await Task.sleep(for: .seconds(1))
                if scanning && token == scanToken { scanSeconds += 1 }
            }
        }
    }

    public func open(_ path: String) {
        start { [self] in
            setFolder(try await ask("children", StoragePathParams(path: path), as: StorageFolder.self))
        }
    }

    public func openFromChange(_ path: String) {
        pane = .folders
        open(path)
    }

    public func setQuery(_ value: String) {
        query = value
        scheduleSearch()
    }

    public func setKindFilter(_ value: StorageKindFilter) {
        kindFilter = value
        filterMenu = nil
    }

    public func setMinSize(_ value: Int64) {
        minSize = value
        filterMenu = nil
        scheduleSearch()
    }

    public func setChangedFilter(_ value: StorageChangedFilter) {
        changedFilter = value
        filterMenu = nil
        scheduleSearch()
    }

    public func clearFilters() {
        kindFilter = .all
        minSize = 0
        changedFilter = .any
        filterMenu = nil
        scheduleSearch()
    }

    public var hasDates: Bool { folder?.has_dates == true }

    public var effectiveChanged: StorageChangedFilter { hasDates ? changedFilter : .any }

    private func scheduleSearch() {
        searchTask?.cancel()
        let text = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard folder != nil, text.count >= 2 else {
            results = nil
            searchUndated = 0
            return
        }
        let size = minSize
        let range = hasDates ? effectiveChanged.range(now: Date().timeIntervalSince1970.rounded(.down)) : nil
        searchTask = Task { [self] in
            try? await Task.sleep(for: .milliseconds(200))
            if Task.isCancelled { return }
            do {
                let found = try await ask(
                    "search", StorageSearchParams(query: text, minBytes: size > 0 ? size : nil, changed: range), as: StorageSearchResult.self
                )
                if Task.isCancelled { return }
                results = found.rows
                searchUndated = found.undated
            } catch {
                if Task.isCancelled { return }
                self.error = Self.describe(error)
            }
        }
    }

    public var listing: Listing {
        storageListing(
            allRows: results ?? folder?.rows ?? [],
            searching: results != nil,
            searchUndated: searchUndated,
            kind: kindFilter,
            minSize: minSize,
            changed: effectiveChanged,
            now: Date().timeIntervalSince1970.rounded(.down)
        )
    }

    public var crumbs: [(name: String, path: String)] {
        guard let folder else { return [] }
        return storageCrumbs(for: folder)
    }

    public func select(_ path: String?) {
        selected = path
        inspect = nil
        clearPreview()
        moveDraft = nil
        inspectTask?.cancel()
        guard let path else { return }
        startPreview(path)
        Task { [self] in await readCompression() }
        inspectTask = Task { [self] in
            do {
                let data = try await ask("storage_inspect", StoragePathParams(path: path), as: StorageInspect.self)
                if !Task.isCancelled, selected == path { inspect = Inspection(path: path, data: data, error: nil) }
            } catch {
                if !Task.isCancelled, selected == path {
                    inspect = Inspection(path: path, data: nil, error: Self.describe(error))
                }
            }
        }
    }

    public static let previewPixels = 512

    public func isPreviewable(_ row: StorageRow) -> Bool {
        storageIsPreviewable(row)
    }

    private func clearPreview() {
        previewTask?.cancel()
        previewTask = nil
        preview = nil
    }

    private func startPreview(_ path: String) {
        guard let row = listing.allRows.first(where: { $0.path == path }), isPreviewable(row), !onNetwork(path) else { return }
        preview = Preview(path: path, phase: .reading)
        previewTask = Task { [self] in
            @MainActor func finish(_ phase: Preview.Phase) {
                if !Task.isCancelled, selected == path { preview = Preview(path: path, phase: phase) }
            }
            do {
                let reply = try await ask("storage_preview", StoragePathParams(path: path), as: StoragePreviewReply.self, timeout: .seconds(60))
                guard !Task.isCancelled, selected == path else { return }
                guard let bytes = Data(base64Encoded: reply.base64), !bytes.isEmpty else {
                    finish(.failed(copy.previewUnreadable))
                    return
                }
                if await host.preloadImage(bytes, Self.previewPixels) {
                    finish(.ready(bytes))
                } else {
                    finish(.failed(copy.previewUnsupported))
                }
            } catch {
                finish(.failed(Self.describe(error)))
            }
        }
    }

    public func openAndWait(_ path: String) async {
        await run { [self] in
            setFolder(try await ask("children", StoragePathParams(path: path), as: StorageFolder.self))
        }
    }

    public func settle() async {
        await inspectTask?.value
        await previewTask?.value
    }

    public func showInFileManager(_ path: String) {
        Task { [self] in
            do {
                try await send("finder_open", StoragePathParams(path: path))
            } catch {
                self.error = Self.describe(error)
            }
        }
    }

    public func copyText(_ text: String) {
        Task { [self] in
            do {
                try await host.writeClipboardText(text)
            } catch {
                self.error = copy.copyFailed(Self.describe(error))
            }
        }
    }

    private func dropRow(_ path: String) {
        if selected == path {
            selected = nil
            inspect = nil
            clearPreview()
        }
        if let current = results {
            results = current.filter { $0.path != path }
        } else if var f = folder {
            f.rows = f.rows.filter { $0.path != path }
            folder = f
        }
    }

    public func askTrash(_ row: StorageRow) {
        start { [self] in
            let id = try await ask("file_identity", StoragePathParams(path: row.path), as: StorageFileIdentity.self)
            itemTrash = ItemTrash(row: row, id: id)
        }
    }

    public func confirmItemTrash(_ item: ItemTrash) {
        itemTrash = nil
        start { [self] in
            do {
                try await send("file_trash", StorageIdentityParams(path: item.row.path, dev: item.id.dev, ino: item.id.ino))
                dropRow(item.row.path)
                try await send("scan_drop", StoragePathParams(path: item.row.path))
            } catch {
                await refreshVolumes()
                throw error
            }
            await refreshVolumes()
        }
    }

    private func finishMove(_ row: StorageRow, _ id: StorageFileIdentity, _ destination: String, copyAcrossVolumes: Bool) async throws {
        do {
            _ = try await ask(
                "file_move",
                StorageMoveParams(path: row.path, dev: id.dev, ino: id.ino, destination: destination, copyAcrossVolumes: copyAcrossVolumes),
                as: StorageMoveResult.self,
                timeout: .seconds(3600)
            )
            dropRow(row.path)
            try await send("scan_drop", StoragePathParams(path: row.path))
        } catch {
            await refreshVolumes()
            throw error
        }
        await refreshVolumes()
    }

    public func startMove(_ row: StorageRow) {
        start { [self] in
            let id = try await ask("file_identity", StoragePathParams(path: row.path), as: StorageFileIdentity.self)
            var destination = lastDestination ?? ""
            if destination.isEmpty { destination = (try? await askNothing("home_path", as: String.self)) ?? "" }
            let draft = MoveDraft(row: row, id: id, destination: destination)
            let chosen: String
            switch try await host.chooseFolder(copy.chooseDestination(row.name), destination.isEmpty ? nil : destination) {
            case .chosen(let folder): chosen = folder
            case .cancelled: return
            case .unsupported:
                moveDraft = draft
                return
            }
            try await planMove(draft, destination: chosen)
        }
    }

    public func setMoveDestination(_ value: String) {
        moveDraft?.destination = value
    }

    public func cancelMove() { moveDraft = nil }

    public func planMove() {
        guard let draft = moveDraft else { return }
        let destination = draft.destination.trimmingCharacters(in: .whitespacesAndNewlines)
        if destination.isEmpty { return }
        start { [self] in try await planMove(draft, destination: destination) }
    }

    private func planMove(_ draft: MoveDraft, destination: String) async throws {
        let plan = try await ask(
            "file_move_plan",
            StorageMovePlanParams(path: draft.row.path, dev: draft.id.dev, ino: draft.id.ino, destination: destination),
            as: StorageMovePlan.self
        )
        lastDestination = destination
        if plan.same_volume {
            try await finishMove(draft.row, draft.id, destination, copyAcrossVolumes: false)
            moveDraft = nil
        } else {
            moveDraft = nil
            itemMove = ItemMove(row: draft.row, id: draft.id, destination: destination, target: plan.target)
        }
    }

    public func confirmItemMove(_ item: ItemMove) {
        itemMove = nil
        start { [self] in
            try await finishMove(item.row, item.id, item.destination, copyAcrossVolumes: true)
        }
    }

    public func loadFindings(force: Bool = false) async {
        if let cached = Self.cachedReport {
            report = cached
            settlePane()
            if force || (autoScan && Self.isStale(cached.scanned_at)) { await refreshFindings() }
            return
        }
        do {
            let saved = try await askNothing("cleanup_cached", as: StorageCleanupReport?.self)
            if let saved, Self.cachedReport == nil {
                Self.cachedReport = saved
                report = saved
                settlePane()
            }
            if force || (autoScan && (saved == nil || Self.isStale(saved?.scanned_at ?? 0))) { await refreshFindings() }
        } catch {
            if autoScan || force { await refreshFindings() }
        }
    }

    public func refreshFindings() async {
        findingsBusy = true
        do {
            let fresh = try await askNothing("cleanup_scan", as: StorageCleanupReport.self, timeout: .seconds(900))
            Self.cachedReport = fresh
            report = fresh
            findingsError = nil
            settlePane()
        } catch {
            findingsError = Self.describe(error)
        }
        findingsBusy = false
    }

    private func settlePane() {
        if !pickedPane, report != nil, eligible.isEmpty { pane = .folders }
    }

    public func choosePane(_ value: Pane) {
        pickedPane = true
        pane = value
    }

    public var eligible: [StorageFinding] {
        report?.eligibleFindings ?? []
    }

    public var others: [StorageFinding] {
        report?.otherFindings ?? []
    }

    public var safeItems: [StorageFinding] { eligible.filter { $0.risk == "safe" } }

    public var freeable: Int64 { report?.freeableBytes ?? 0 }

    public var groups: [StorageFindingGroup] { StorageFindingGroup.group(eligible) }

    public func toggleGroup(_ key: String) {
        if openGroups.contains(key) { openGroups.remove(key) } else { openGroups.insert(key) }
    }

    public func confirmMove(_ request: PendingTrash) {
        pending = nil
        start { [self] in
            let items = request.items.map { StorageCleanupItem(rule_id: $0.rule_id, path: $0.path, dev: $0.dev, ino: $0.ino) }
            let result = try await ask(
                "cleanup_apply", StorageCleanupApplyParams(items: items), as: StorageCleanupApplyResult.self, timeout: .seconds(900)
            )
            if let activity = result.activity_id {
                undo = Undo(id: activity, text: copy.movedToTrash(result.moved_bytes, result.skipped.count))
            } else if !result.skipped.isEmpty {
                error = result.skipped.map { "\(storageShortPath($0.path)): \($0.reason)" }.joined(separator: "\n")
            }
            await refreshVolumes()
            await loadFindings(force: true)
        }
    }

    public func undoMove() {
        guard let current = undo else { return }
        start { [self] in
            _ = try await ask("cleanup_restore", StorageIdParams(id: current.id), as: StorageAny.self, timeout: .seconds(900))
            undo = nil
            await loadFindings(force: true)
        }
    }

    public func eject(_ volume: StorageVolume) {
        ejecting = volume.mount_point
        ejectError = nil
        Task { [self] in
            do {
                try await send("eject", StorageMountParams(mount: volume.mount_point), timeout: .seconds(120))
            } catch {
                ejectError = "\(volume.name): \(Self.describe(error))"
            }
            ejecting = nil
            await refreshVolumes()
        }
    }

    public func openFullDiskAccess() {
        Task { [self] in
            do {
                try await send("fda_request", EngineEmpty())
            } catch {
                self.error = Self.describe(error)
            }
        }
    }

    private static let staleSeconds: Double = 10 * 60
    private static func isStale(_ secs: Double, now: Date = Date()) -> Bool {
        now.timeIntervalSince1970 - secs > staleSeconds
    }

    private static let snapshotSeconds: Double = 6 * 60 * 60
    private static func isOld(_ secs: Double, now: Date = Date()) -> Bool {
        now.timeIntervalSince1970 - secs > snapshotSeconds
    }

    static func describe(_ error: any Error) -> String {
        if let engine = error as? EngineError { return engine.message }
        return String(describing: error)
    }
}

/// A reply whose content is not read.
private struct StorageAny: Decodable, Sendable {
    init(from decoder: any Decoder) throws {}
}
