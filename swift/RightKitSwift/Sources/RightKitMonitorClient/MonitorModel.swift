import Foundation
import Observation
import RightKitEngineClient

/// What the host's notch bridge gives the monitor. The host adapts its own bridge to this.
public protocol MonitorNotchSource: Sendable {
    func state() async -> Data?
    func command(_ json: Data) async throws
    func stateUpdates() -> AsyncStream<Data>
}

/// The words and error text a host supplies. The model holds no user-facing copy of its own.
public struct MonitorCopy: Sendable {
    public let askingToQuit: String
    public let quitDone: String
    public let quitNotConfirmed: String
    public let forceQuitDone: String
    public let forceQuitNotConfirmed: String
    public let describeError: @Sendable (any Error) -> String

    public init(
        askingToQuit: String,
        quitDone: String,
        quitNotConfirmed: String,
        forceQuitDone: String,
        forceQuitNotConfirmed: String,
        describeError: @escaping @Sendable (any Error) -> String
    ) {
        self.askingToQuit = askingToQuit
        self.quitDone = quitDone
        self.quitNotConfirmed = quitNotConfirmed
        self.forceQuitDone = forceQuitDone
        self.forceQuitNotConfirmed = forceQuitNotConfirmed
        self.describeError = describeError
    }
}

@MainActor
@Observable
public final class MonitorModel {
    private let engine: any EngineClient
    private let notch: any MonitorNotchSource
    private let copy: MonitorCopy
    private let history = MonMetricsStore()

    public private(set) var status: MonStatus?
    public private(set) var procs: [MonProcess] = []
    public private(set) var latest: MonSample?
    public private(set) var notchState: MonNotchState?
    public private(set) var notchRead = false
    public private(set) var loadError: String?

    public var query = ""
    public var sort: MonSortKey = .memory
    public var dir: MonSortDir = .desc
    public var minutes = 15
    public var sensorsOpen = false
    public var showAll = false
    public var expanded: String?
    public private(set) var notes: [String: String] = [:]
    public private(set) var stuck: Set<String> = []
    public private(set) var busy: String?
    public private(set) var inspect: MonInspectState?
    public var confirmForce = false
    public private(set) var pendingForce: MonProcess?
    public private(set) var procHistory: [String: [MonProcSample]] = [:]

    public static let historySamples = 120
    public static let historyProcesses = 2000
    public static let rowLimit = 150

    public init(engine: any EngineClient, notch: any MonitorNotchSource, copy: MonitorCopy) {
        self.engine = engine
        self.notch = notch
        self.copy = copy
    }

    public func load() async {
        async let procsTask: Void = refreshProcesses()
        async let metricsTask: Void = refreshMetrics()
        async let notchTask: Void = readNotch()
        _ = await (procsTask, metricsTask, notchTask)
    }

    public func runProcesses(initialLoad: Bool) async {
        if initialLoad { await refreshProcesses() }
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(3))
            if Task.isCancelled { break }
            await refreshProcesses()
        }
    }

    public func runMetrics(initialLoad: Bool) async {
        if initialLoad { await refreshMetrics() }
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(2))
            if Task.isCancelled { break }
            await refreshMetrics()
        }
    }

    public func followNotch() async {
        await readNotch()
        for await data in notch.stateUpdates() {
            if Task.isCancelled { break }
            notchState = MonNotchState.parse(data)
            notchRead = true
        }
    }

    public func watchSensors() async {
        guard MonPlatform.isWindows else { return }
        let payload = Data(#"{"command":"watchSensors"}"#.utf8)
        while !Task.isCancelled {
            try? await notch.command(payload)
            try? await Task.sleep(for: .seconds(8))
        }
    }

    public func readNotch() async {
        notchState = MonNotchState.parse(await notch.state())
        notchRead = true
    }

    public func refreshProcesses() async {
        do {
            async let statusTask = MonEngine.call(engine, "status", as: MonStatus.self, timeout: .seconds(10))
            async let rowsTask = MonEngine.call(engine, "process_rows", as: [MonProcess].self, timeout: .seconds(20))
            let (newStatus, rows) = try await (statusTask, rowsTask)
            status = newStatus
            procs = rows
            record(rows, at: Date())
            loadError = nil
        } catch {
            loadError = copy.describeError(error)
        }
    }

    public func refreshMetrics() async {
        do {
            try await history.poll(engine)
            latest = history.latest
        } catch {
            if loadError == nil { loadError = copy.describeError(error) }
        }
    }

    private func record(_ rows: [MonProcess], at now: Date) {
        var map = procHistory
        var live = Set<String>()
        for row in rows {
            let id = row.historyKey
            live.insert(id)
            var samples = map[id] ?? []
            let total = row.diskIo.map { $0.totalReadBytes + $0.totalWrittenBytes }
            let members = row.members
                .map { "\($0.identity.pid):\($0.identity.startTime)" }
                .joined(separator: ",")
            let prev = samples.last
            let seconds = prev.map { now.timeIntervalSince($0.at) } ?? 0
            var disk: Double?
            if let prev, let prevTotal = prev.total, let total, prev.members == members,
               total >= prevTotal, seconds > 0, seconds <= 10 {
                disk = (total - prevTotal) / seconds
            }
            samples.append(
                MonProcSample(
                    cpu: row.cpuUsagePercent, memory: row.memoryBytes, disk: disk, total: total,
                    members: members, at: now))
            if samples.count > Self.historySamples { samples.removeFirst(samples.count - Self.historySamples) }
            map[id] = samples
        }
        for id in Array(map.keys) where !live.contains(id) { map[id] = nil }
        for id in Array(map.keys) {
            if map.count <= Self.historyProcesses { break }
            map[id] = nil
        }
        procHistory = map
    }

    public var notchDown: Bool { notchRead && notchState == nil }

    public var system: MonSystemReadings? { notchState?.system }

    public var sensorCount: Int {
        (system?.fans?.filter { $0.rpm != nil || $0.percent != nil }.count ?? 0)
            + (system?.temperatures?.count ?? 0) + (system?.battery != nil ? 1 : 0)
    }

    public var topMemory: Set<String> {
        Set(procs.sorted { $0.memoryBytes > $1.memoryBytes }.prefix(3).map { $0.key })
    }

    public var trimmedQuery: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }

    public var visible: [MonProcess] {
        let q = trimmedQuery.lowercased()
        let rows = q.isEmpty ? procs : procs.filter { MonProcessRules.matches($0, query: q) }
        let order = comparator(sort, dir)
        return rows.enumerated().sorted { a, b in
            let result = order(a.element, b.element)
            return result == 0 ? a.offset < b.offset : result < 0
        }.map { $0.element }
    }

    public var leader: MonProcess? {
        let key: MonSortKey = sort == .cpu ? .cpu : .memory
        let order = comparator(key, .desc)
        return procs.enumerated().min { a, b in
            let result = order(a.element, b.element)
            return result == 0 ? a.offset < b.offset : result < 0
        }?.element
    }

    private func comparator(_ key: MonSortKey, _ dir: MonSortDir) -> (MonProcess, MonProcess) -> Int {
        { a, b in
            let order: Int
            switch key {
            case .name:
                let x = a.name.lowercased()
                let y = b.name.lowercased()
                order = x == y ? 0 : (x < y ? -1 : 1)
            case .cpu:
                order = Self.compare(a.cpuUsagePercent, b.cpuUsagePercent)
            case .memory:
                order = Self.compare(a.memoryBytes, b.memoryBytes)
            case .threads, .started:
                let x = key == .threads ? a.threads : a.startedAt
                let y = key == .threads ? b.threads : b.startedAt
                if x == nil || y == nil { return x == nil && y == nil ? 0 : (x == nil ? 1 : -1) }
                order = Self.compare(x ?? 0, y ?? 0)
            }
            return dir == .asc ? order : -order
        }
    }

    private static func compare(_ x: Double, _ y: Double) -> Int { x == y ? 0 : (x < y ? -1 : 1) }

    public func chooseSort(_ key: MonSortKey, fromHeader: Bool) {
        if fromHeader && key == sort {
            dir = dir.flipped
            return
        }
        sort = key
        dir = key.defaultDir
    }

    private func note(_ key: String, _ text: String) {
        notes[key] = text
    }

    public func reveal(_ row: MonProcess) async {
        guard let path = row.executable else { return }
        do {
            _ = try await MonEngine.call(
                engine, "reveal", MonRevealParams(path: path), as: EngineEmpty?.self, timeout: .seconds(10))
        } catch {
            note(row.key, copy.describeError(error))
        }
    }

    public func quit(_ row: MonProcess) async {
        busy = row.key
        note(row.key, copy.askingToQuit)
        do {
            let outcome = try await MonEngine.call(
                engine, "process_quit", MonProcessParams(key: row.key, pid: row.lead.pid, startTime: row.lead.startTime),
                as: String.self, timeout: .seconds(30))
            if outcome == "quit" {
                note(row.key, copy.quitDone)
            } else {
                note(row.key, copy.quitNotConfirmed)
                stuck.insert(row.key)
            }
        } catch {
            note(row.key, copy.describeError(error))
        }
        busy = nil
    }

    public func askForce(_ row: MonProcess) {
        pendingForce = row
        confirmForce = true
    }

    public func forceConfirmed() async {
        guard let row = pendingForce else { return }
        pendingForce = nil
        busy = row.key
        do {
            let outcome = try await MonEngine.call(
                engine, "process_force_quit", MonProcessParams(key: row.key, pid: row.lead.pid, startTime: row.lead.startTime),
                as: String.self, timeout: .seconds(30))
            note(row.key, outcome == "quit" ? copy.forceQuitDone : copy.forceQuitNotConfirmed)
        } catch {
            note(row.key, copy.describeError(error))
        }
        busy = nil
    }

    public func toggleInspect(_ row: MonProcess) {
        if inspect?.row.key == row.key {
            inspect = nil
        } else {
            inspect = MonInspectState(row: row, result: nil, error: nil, loading: true)
            Task { await readInspect(row) }
        }
    }

    public func refreshInspect() {
        guard let current = inspect else { return }
        inspect = MonInspectState(row: current.row, result: current.result, error: nil, loading: true)
        Task { await readInspect(current.row) }
    }

    public func closeInspect() { inspect = nil }

    private func readInspect(_ row: MonProcess) async {
        do {
            let result = try await MonEngine.call(
                engine, "process_inspect", MonInspectParams(pid: row.lead.pid, startTime: row.lead.startTime),
                as: MonInspection.self, timeout: .seconds(30))
            if let current = inspect, current.row.key == row.key {
                inspect = MonInspectState(row: current.row, result: result, error: nil, loading: false)
            }
        } catch {
            if let current = inspect, current.row.key == row.key {
                inspect = MonInspectState(row: current.row, result: current.result, error: copy.describeError(error), loading: false)
            }
        }
    }

    public func chartWindow(minutes: Int) -> MonWindow? {
        _ = latest
        return history.window(minutes: minutes)
    }

    /// The binned history for a span of minutes. Empty until a sample exists.
    public func binnedSlots(minutes: Int, pick: (MonSample) -> Double?) -> [MonSlot] {
        _ = latest
        return history.binnedSlots(minutes: minutes, pick: pick)
    }
}
