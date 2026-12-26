import Foundation
import Observation
import RightKitEngineClient
import RightKitHub

@MainActor
@Observable
public final class OverviewModel {
    private let engine: any EngineClient
    private let notch: any HubNotchBridge
    private let describeError: @Sendable (any Error) -> String
    private let history = MonMetricsStore()

    public private(set) var status: MonStatus?
    public private(set) var recent: [MonSample] = []
    public private(set) var volumes: [OvVolume]?
    public private(set) var cleanup: OvSaved<OvCleanup> = .reading
    public private(set) var apps: OvSaved<OvCachedApps> = .reading
    public private(set) var updates: OvSaved<OvUpdateReport> = .reading
    public private(set) var notchState: MonNotchState?
    public private(set) var notchRead = false
    public private(set) var liveError: String?

    public init(engine: any EngineClient, notch: any HubNotchBridge, describeError: @escaping @Sendable (any Error) -> String) {
        self.engine = engine
        self.notch = notch
        self.describeError = describeError
    }

    public func load() async {
        async let live: Void = refreshLive()
        async let drives: Void = refreshVolumes()
        async let saved: Void = readSaved()
        async let notchTask: Void = readNotch()
        _ = await (live, drives, saved, notchTask)
    }

    public func run(initialLoad: Bool) async {
        if initialLoad { await load() }
        var round = 0
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(3))
            if Task.isCancelled { break }
            round += 1
            await refreshLive()
            if round % 10 == 0 { await refreshVolumes() }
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

    public func readNotch() async {
        notchState = MonNotchState.parse(await notch.state())
        notchRead = true
    }

    public func refreshLive() async {
        do {
            status = try await MonEngine.call(engine, "status", as: MonStatus.self, timeout: .seconds(10))
            liveError = nil
        } catch {
            liveError = describeError(error)
        }
        do {
            try await history.poll(engine)
            recent = history.lastMinutes(10)
        } catch {
            if liveError == nil { liveError = describeError(error) }
        }
    }

    public func refreshVolumes() async {
        do {
            volumes = try await MonEngine.call(engine, "volumes", as: [OvVolume].self, timeout: .seconds(20))
        } catch {
            volumes = []
        }
    }

    private func readSaved() async {
        async let cleanupRead: Void = readCleanup()
        async let appsRead: Void = readApps()
        async let updatesRead: Void = readUpdates()
        _ = await (cleanupRead, appsRead, updatesRead)
    }

    private func readCleanup() async {
        do {
            let report = try await MonEngine.call(engine, "cleanup_cached", as: OvCleanup?.self, timeout: .seconds(10))
            cleanup = report.map { OvSaved<OvCleanup>.value($0) } ?? OvSaved<OvCleanup>.missing
        } catch {
            cleanup = .missing
        }
    }

    private func readApps() async {
        do {
            let cached = try await MonEngine.call(engine, "apps_cached", as: OvCachedApps.self, timeout: .seconds(10))
            apps = .value(cached)
        } catch {
            apps = .missing
        }
    }

    private func readUpdates() async {
        do {
            let report = try await MonEngine.call(engine, "apps_updates_cached", as: OvUpdateReport.self, timeout: .seconds(10))
            updates = .value(report)
        } catch {
            updates = .missing
        }
    }

    public var cpu: Double? { status?.cpu }
    public var memUsed: Double? { status?.memUsed }
    public var memTotal: Double? { status?.memTotal }
    public var swapUsed: Double? { status?.swapUsed }
    public var swapTotal: Double? { status?.swapTotal }
    public var pressure: String? { status?.pressure }

    public var memFraction: Double {
        guard let memUsed, let memTotal, memTotal > 0 else { return 0 }
        return memUsed / memTotal
    }

    public var drives: [OvVolume] { (volumes ?? []).filter { $0.isLocalDrive } }

    public var fullest: OvVolume? {
        var best: OvVolume?
        for drive in drives where drive.used > (best?.used ?? -1) { best = drive }
        return best
    }

    public var memLevel: MonLevel {
        max(MonLevel.usage(memFraction), pressure.map { MonLevel.pressure($0) } ?? .ok)
    }

    public var cpuLevel: MonLevel { MonLevel.usage((cpu ?? 0) / 100) }

    public var diskLevel: MonLevel { fullest.map { MonLevel.usage($0.used) } ?? .ok }

    public var swapBusy: Bool {
        guard let swapUsed, let memTotal, memTotal > 0 else { return false }
        return swapUsed / memTotal >= 0.5
    }

    public var canGo: Double {
        guard let report = cleanup.value else { return 0 }
        return report.safeBytes + report.reviewBytes
    }

    public var installedCount: Int { apps.value?.apps.count ?? 0 }
    public var installedBytes: Double { (apps.value?.apps ?? []).reduce(0) { $0 + ($1.sizeBytes ?? 0) } }

    public var updatesAvailable: Int { updates.value?.apps.filter { $0.state == "available" }.count ?? 0 }

    public var permissionsMissing: Int {
        (notchState?.permissions ?? []).filter { $0.required == true && $0.status != "granted" }.count
    }

    public var notchDown: Bool { notchRead && notchState == nil }

    public var connectedAccounts: [MonAccount] { (notchState?.accounts ?? []).filter { $0.connected == true } }

    public var network: (down: Double, up: Double, kind: String?)? {
        if let reading = notchState?.system?.network {
            return (reading.down, reading.up, reading.kind)
        }
        if let sample = recent.last(where: { $0.netDown != nil && $0.netUp != nil }),
           let down = sample.netDown, let up = sample.netUp {
            return (down, up, nil)
        }
        return nil
    }
}
