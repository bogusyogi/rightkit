#if os(macOS)
import AppKit
import Foundation

public struct RightKitVolume: Sendable {
    /// The volume UUID, or the mount path when it has none.
    public let id: String
    public let name: String
    public let total: Int64
    public let free: Int64
    /// Space macOS would free on demand, when it is large enough to matter.
    public let reclaimable: Int64?
    /// The BSD device name, such as `disk3s1`.
    public let device: String?
    public let mount: URL
    public let isInternal: Bool
    public let isStartup: Bool

    public var usedFraction: Double { min(Double(max(total - free, 0)) / Double(total), 1) }
}

/// Which of the volumes a summary leads with.
public struct RightKitVolumeRoles: Sendable {
    /// The startup volume, else the first internal one, else the first.
    public let inside: RightKitVolume
    /// The first other volume that is not internal.
    public let external: RightKitVolume?
    /// Every volume, `inside` first.
    public let ordered: [RightKitVolume]

    /// Nil without volumes.
    public init?(_ volumes: [RightKitVolume]) {
        guard let inside = volumes.first(where: \.isStartup) ?? volumes.first(where: \.isInternal) ?? volumes.first
        else { return nil }
        self.inside = inside
        external = volumes.first { !$0.isInternal && $0.id != inside.id }
        ordered = [inside] + volumes.filter { $0.id != inside.id }
    }
}

/// Local, writable, browsable volumes, cached briefly and forgotten when volumes change.
public final class RightKitVolumeCatalog: @unchecked Sendable {
    private static let keys: [URLResourceKey] = [
        .volumeIsLocalKey, .volumeIsBrowsableKey, .volumeIsReadOnlyKey, .volumeIsInternalKey,
        .volumeNameKey, .volumeUUIDStringKey, .volumeTotalCapacityKey, .volumeAvailableCapacityKey,
    ]

    private let capacityLifetime: TimeInterval
    private let importantUsageLifetime: TimeInterval
    private let reclaimableMinimumBytes: Int64
    private let reclaimableMinimumFraction: Double
    private let lock = NSLock()
    private var cached: (at: Date, volumes: [RightKitVolume])?
    private var importantUsage: (at: Date, bytes: [String: Int64])?
    private var observers: [NSObjectProtocol] = []

    public init(
        capacityLifetime: TimeInterval = 10, importantUsageLifetime: TimeInterval = 60,
        reclaimableMinimumBytes: Int64 = 1_000_000_000, reclaimableMinimumFraction: Double = 0.02
    ) {
        self.capacityLifetime = capacityLifetime
        self.importantUsageLifetime = importantUsageLifetime
        self.reclaimableMinimumBytes = reclaimableMinimumBytes
        self.reclaimableMinimumFraction = reclaimableMinimumFraction
        observers = [NSWorkspace.didMountNotification, NSWorkspace.didUnmountNotification,
                     NSWorkspace.didRenameVolumeNotification].map {
            NSWorkspace.shared.notificationCenter.addObserver(forName: $0, object: nil, queue: nil) { [weak self] _ in
                self?.forget()
            }
        }
    }

    deinit {
        observers.forEach { NSWorkspace.shared.notificationCenter.removeObserver($0) }
    }

    public func forget() {
        lock.lock()
        cached = nil
        importantUsage = nil
        lock.unlock()
    }

    public func volumes() -> [RightKitVolume] {
        lock.lock()
        if let cached, Date().timeIntervalSince(cached.at) < capacityLifetime {
            lock.unlock()
            return cached.volumes
        }
        lock.unlock()
        let fresh = read()
        lock.lock()
        cached = (Date(), fresh)
        lock.unlock()
        return fresh
    }

    private func read() -> [RightKitVolume] {
        let urls = FileManager.default.mountedVolumeURLs(
            includingResourceValuesForKeys: Self.keys, options: [.skipHiddenVolumes]) ?? []
        lock.lock()
        let knownImportant = importantUsage
        lock.unlock()
        let importantIsFresh = knownImportant.map {
            Date().timeIntervalSince($0.at) < importantUsageLifetime
        } ?? false
        var important = importantIsFresh ? (knownImportant?.bytes ?? [:]) : [:]
        let volumes: [RightKitVolume] = urls.compactMap { url in
            guard let values = try? url.resourceValues(forKeys: Set(Self.keys)),
                  values.volumeIsLocal == true, values.volumeIsBrowsable == true,
                  values.volumeIsReadOnly != true,
                  let total = values.volumeTotalCapacity.map(Int64.init), total > 0
            else { return nil }
            guard let free = values.volumeAvailableCapacity.map(Int64.init) else { return nil }
            if !importantIsFresh, let bytes = Self.importantBytes(url) { important[url.path] = bytes }
            let reclaimable = important[url.path].map { max($0 - free, 0) }.flatMap { extra in
                extra >= reclaimableMinimumBytes && Double(extra) >= Double(total) * reclaimableMinimumFraction
                    ? extra : nil
            }
            return RightKitVolume(
                id: values.volumeUUIDString ?? url.path, name: values.volumeName ?? url.lastPathComponent,
                total: total, free: free, reclaimable: reclaimable, device: Self.mountDevice(url.path),
                mount: url, isInternal: values.volumeIsInternal == true, isStartup: url.path == "/")
        }
        if !importantIsFresh {
            lock.lock()
            importantUsage = (Date(), important)
            lock.unlock()
        }
        return volumes
    }

    private static func importantBytes(_ url: URL) -> Int64? {
        (try? url.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]))?
            .volumeAvailableCapacityForImportantUsage
    }

    private static func mountDevice(_ path: String) -> String? {
        var info = statfs()
        guard statfs(path, &info) == 0 else { return nil }
        let from = withUnsafeBytes(of: &info.f_mntfromname) {
            String(cString: $0.bindMemory(to: CChar.self).baseAddress!)
        }
        return from.hasPrefix("/dev/") ? String(from.dropFirst(5)) : nil
    }
}
#endif
