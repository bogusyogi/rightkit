import Foundation
import Observation
import RightKitEngineClient

@MainActor
@Observable
public final class AppsModel {
    public static let unusedDays: Int64 = AppsRules.unusedDays

    public let startup: StartupModel

    public var apps: [AppsAPI.Entry] = []
    public var loaded = false
    public var refreshing = false
    public var updates: [String: AppsAPI.Update] = [:]
    public var updatesAt: Int64?
    public var checking = false
    public var icons: [String: AppIcon] = [:]
    public var jobs: [String: AppsUpdateJob] = [:]
    public var query = ""
    public var filter: AppsFilter = .all
    public var open: AppDetailModel?
    public var error: String?
    public var aboutOpen = false

    private let client: AppsClient
    private let copy: AppsCopy
    private let resyncTopic: String

    private static let topics = [
        "apps-row", "apps-inventory", "apps-icon",
        "apps-update-row", "apps-updates-done", "apps-update-job",
    ]
    @ObservationIgnored private var details: [String: AppDetailModel] = [:]
    @ObservationIgnored private var iconsAsked: Set<String> = []
    @ObservationIgnored private var started = false
    @ObservationIgnored private var refreshBegan: Int64 = 0
    @ObservationIgnored private var checkBegan: Int64 = 0
    @ObservationIgnored private var versionBefore: [String: String] = [:]
    @ObservationIgnored private var live = true

    /// `resyncTopic` is the topic the host gives the engine's `resync` frame.
    public init(engine: any EngineClient, copy: AppsCopy, resyncTopic: String) {
        client = AppsClient(engine: engine)
        self.copy = copy
        self.resyncTopic = resyncTopic
        startup = StartupModel(client: AppsClient(engine: engine))
    }

    public func load(live: Bool = true) async {
        if started { return }
        started = true
        self.live = live
        if let saved = try? await client.cached(), !saved.apps.isEmpty {
            apps = saved.apps
        }
        loaded = true
        if live { startRefresh() }
        if let saved = try? await client.updatesCached() {
            updates = AppsRules.byPath(saved.apps)
            updatesAt = saved.checkedAt
        }
        if live { startUpdateCheck(force: false) }
        await requestIcons(waiting: !live)
    }

    public func startRefresh() {
        if refreshing { return }
        refreshing = true
        error = nil
        Task { [weak self] in
            await self?.runRefresh()
        }
    }

    private func runRefresh() async {
        refreshBegan = AppsRules.now()
        do {
            try await client.refresh()
        } catch {
            refreshing = false
            self.error = EngineWire.describe(error)
        }
    }

    public func startUpdateCheck(force: Bool) {
        if checking { return }
        checking = true
        Task { [weak self] in
            await self?.runUpdateCheck(force: force)
        }
    }

    private func runUpdateCheck(force: Bool) async {
        checkBegan = AppsRules.now()
        do {
            try await client.updatesRefresh(force: force)
        } catch {
            checking = false
            self.error = EngineWire.describe(error)
        }
    }

    public func startUpdate(path: String) {
        jobs[path] = AppsUpdateJob(state: .running, message: copy.updateStarting)
        versionBefore[path] = apps.first { $0.path == path }?.version ?? updates[path]?.installedVersion
        Task { [weak self] in
            await self?.runUpdate(path: path)
        }
    }

    private func runUpdate(path: String) async {
        let outcome: String
        do {
            outcome = try await client.update(path: path)
        } catch {
            jobs[path] = AppsUpdateJob(state: .failed, message: EngineWire.describe(error))
            versionBefore[path] = nil
            return
        }
        if outcome != "running" {
            versionBefore[path] = nil
            let message = outcome == "store" ? copy.openedInStore : copy.openedUpdater
            jobs[path] = AppsUpdateJob(state: .done, message: message)
            return
        }
    }

    public func requestIcons(waiting: Bool) async {
        let wanted = apps.map(\.path).filter { !iconsAsked.contains($0) }
        if wanted.isEmpty { return }
        iconsAsked.formUnion(wanted)
        if waiting {
            await fetchIcons(wanted)
        } else {
            Task { [weak self] in
                await self?.fetchIcons(wanted)
            }
        }
    }

    private func fetchIcons(_ paths: [String]) async {
        var start = 0
        while start < paths.count {
            let batch = Array(paths[start..<min(start + 200, paths.count)])
            start += 200
            guard let ready = try? await client.icons(paths: batch) else {
                iconsAsked.subtract(batch)
                continue
            }
            for path in batch {
                if let url = ready[path], let icon = AppIcon.decode(dataURL: url) {
                    icons[path] = icon
                }
            }
        }
    }

    public func run() async {
        let fallback = Task { [weak self] in
            try? await Task.sleep(for: .seconds(4))
            if Task.isCancelled { return }
            await self?.load()
        }
        defer { fallback.cancel() }
        for await event in EngineEventStream.resubscribing(client.engine, topics: Self.topics, resyncTopic: resyncTopic) {
            if event.topic == resyncTopic {
                await resync()
            } else {
                await handle(event)
            }
        }
    }

    private func resync() async {
        if started {
            await reread()
        } else {
            await load()
        }
    }

    private func reread() async {
        if let saved = try? await client.cached() {
            if !saved.apps.isEmpty { apps = saved.apps }
            if refreshing {
                refreshing = false
                if !AppsRules.answered(at: saved.savedAt, since: refreshBegan) { startRefresh() }
            }
        }
        if let saved = try? await client.updatesCached() {
            updates = AppsRules.byPath(saved.apps)
            updatesAt = saved.checkedAt
            if checking {
                checking = false
                if !AppsRules.answered(at: saved.checkedAt, since: checkBegan) { startUpdateCheck(force: false) }
            }
        }
        for (path, job) in jobs where job.state == .running {
            if let before = versionBefore[path],
                let current = try? await client.summary(path: path).version,
                current != before
            {
                finishJob(path, AppsUpdateJob(state: .done, message: copy.updatedByPackageManager))
            } else {
                jobs[path] = AppsUpdateJob(state: .unconfirmed, message: copy.updateLost)
            }
        }
        iconsAsked = iconsAsked.filter { icons[$0] != nil }
        await requestIcons(waiting: false)
    }

    private struct IconEvent: Decodable {
        let path: String
        let dataUrl: String?

        enum CodingKeys: String, CodingKey {
            case path
            case dataUrl = "data_url"
        }
    }

    private struct JobEvent: Decodable {
        let path: String
        let state: String
        let message: String
    }

    private func handle(_ event: EngineEvent) async {
        let decoder = JSONDecoder()
        switch event.topic {
        case "apps-row":
            guard let row = try? decoder.decode(AppsAPI.Entry.self, from: event.payload) else { return }
            AppsRules.upsert(row, into: &apps)
        case "apps-inventory":
            guard let list = try? decoder.decode([AppsAPI.Entry].self, from: event.payload) else { return }
            apps = list
            refreshing = false
            loaded = true
            await requestIcons(waiting: false)
        case "apps-update-row":
            guard let row = try? decoder.decode(AppsAPI.Update.self, from: event.payload) else { return }
            updates[row.path] = row
        case "apps-updates-done":
            guard let report = try? decoder.decode(AppsAPI.UpdateReport.self, from: event.payload) else { return }
            updates = AppsRules.byPath(report.apps)
            updatesAt = report.checkedAt
            checking = false
        case "apps-icon":
            guard let icon = try? decoder.decode(IconEvent.self, from: event.payload),
                let url = icon.dataUrl, let decoded = AppIcon.decode(dataURL: url)
            else { return }
            icons[icon.path] = decoded
        case "apps-update-job":
            guard let job = try? decoder.decode(JobEvent.self, from: event.payload) else { return }
            let state = AppsUpdateJob.State(wire: job.state)
            if state == .done {
                finishJob(job.path, AppsUpdateJob(state: .done, message: job.message))
            } else {
                jobs[job.path] = AppsUpdateJob(state: state, message: job.message)
            }
        default:
            break
        }
    }

    private func finishJob(_ path: String, _ job: AppsUpdateJob) {
        jobs[path] = job
        versionBefore[path] = nil
        startUpdateCheck(force: false)
        startRefresh()
    }

    public var shown: [AppsAPI.Entry] {
        AppsRules.shown(
            apps: apps,
            updates: updates,
            query: query,
            filter: filter,
            now: AppsRules.now()
        )
    }

    public var updateCount: Int {
        AppsRules.updateCount(apps: apps, updates: updates)
    }

    public var isFiltered: Bool {
        AppsRules.isFiltered(query: query, filter: filter)
    }

    public func clearFilters() {
        query = ""
        filter = .all
    }

    public func openDetail(_ app: AppsAPI.Entry) {
        let model = details[app.path] ?? AppDetailModel(app: app, client: client, copy: copy)
        details[app.path] = model
        model.prepareToOpen()
        open = model
        Task { [weak model] in
            await model?.load()
        }
    }

    public func openDetail(path: String) async {
        do {
            let entry = try await client.summary(path: path)
            openDetail(entry)
        } catch {
            self.error = EngineWire.describe(error)
        }
    }

    public func closeDetail() {
        open = nil
        if live { startRefresh() }
    }

    public func reveal(_ path: String) async {
        do {
            try await client.reveal(path: path)
        } catch {
            self.error = EngineWire.describe(error)
        }
    }
}
