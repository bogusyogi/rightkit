#if os(macOS)
import Foundation
import RightKitWatch

@MainActor
public final class RightKitClaudeAccountWatcher {
    private let configURL: URL
    private let onSwitch: () -> Void
    private var lastAccount: String?
    private var lastModified: Date?
    private var timer: Timer?
    private var polling = false
    private var folderWatcher: RightKitWatcher?
    private let readQueue: DispatchQueue

    public init(configURL: URL, queueLabel: String, onSwitch: @escaping () -> Void) {
        self.configURL = configURL
        self.readQueue = DispatchQueue(label: queueLabel, qos: .utility)
        self.onSwitch = onSwitch
    }

    /// Where Claude Desktop keeps the signed-in account, under `home`.
    public nonisolated static func defaultConfigURL(home: URL) -> URL {
        RightKitClaudeDesktopSessionIndex.supportFolder(home: home).appendingPathComponent("config.json")
    }

    public func start() {
        guard timer == nil else { return }
        lastAccount = Self.account(at: configURL)
        lastModified = Self.modified(configURL)
        schedule(every: 15)
        watchFolder()
    }

    private func watchFolder() {
        guard folderWatcher == nil else { return }
        let folder = configURL.deletingLastPathComponent().path
        guard FileManager.default.fileExists(atPath: folder) else { return }
        folderWatcher = try? RightKitWatcher(RightKitWatchConfiguration(paths: [folder]), queue: .main) {
            [weak self] _ in
            MainActor.assumeIsolated { self?.poll() }
        }
    }

    private func schedule(every interval: TimeInterval) {
        timer?.invalidate()
        let timer = Timer(timeInterval: interval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.poll() }
        }
        timer.tolerance = interval / 4
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    private func poll() {
        guard !polling else { return }
        polling = true
        let url = configURL, known = lastModified
        readQueue.async { [weak self] in
            let modified = Self.modified(url)
            let account = modified != known ? Self.account(at: url) : nil
            DispatchQueue.main.async {
                MainActor.assumeIsolated { self?.apply(modified: modified, account: account) }
            }
        }
    }

    private func apply(modified: Date?, account: String?) {
        polling = false
        guard modified != lastModified else { return }
        lastModified = modified
        guard let account, account != lastAccount else { return }
        lastAccount = account
        onSwitch()
    }

    nonisolated private static func modified(_ url: URL) -> Date? {
        (try? FileManager.default.attributesOfItem(atPath: url.path))?[.modificationDate] as? Date
    }

    public nonisolated static func account(at url: URL) -> String? {
        guard let data = try? Data(contentsOf: url),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let id = object["lastKnownAccountUuid"] as? String, !id.isEmpty else { return nil }
        return id
    }
}
#endif
