#if os(macOS)
import Foundation
import RightKitWatch

/// The layout of Claude Desktop's `claude-code-sessions` folder: one folder per account, then per
/// organisation, then `local_<id>.json` records.
public enum RightKitClaudeDesktopSessionFiles {
    /// Whether a change at `path` can alter the chats of `account`.
    public static func affectsRecords(path: String, kind: RightKitWatchItemKind, account: String) -> Bool {
        let parts = path.split(separator: "/", omittingEmptySubsequences: true)
        guard parts.count >= 3 else { return true }
        let name = parts[parts.count - 1]
        let parent = parts[parts.count - 2]
        let grand = parts[parts.count - 3]
        if parent.count == 36, grand.lowercased() == account.lowercased() {
            return (name.hasPrefix("local_") && name.hasSuffix(".json"))
                || name.hasPrefix("deleted_") || name == "archived-sessions.idx"
        }
        if parent.lowercased() == account.lowercased(), name.count == 36 {
            return !kind.isDisjoint(with: [.created, .removed, .renamed])
        }
        return false
    }

    private static let accountParents = ["claude-code-sessions", "local-agent-mode-sessions"]

    /// The accounts with a folder under Claude Desktop's data folder `root`, and when each last changed.
    public static func accountFolders(in root: URL) -> [String: Date] {
        var found: [String: Date] = [:]
        for parent in accountParents {
            let dir = root.appendingPathComponent(parent, isDirectory: true)
            guard let children = try? FileManager.default.contentsOfDirectory(
                at: dir, includingPropertiesForKeys: [.isDirectoryKey, .contentModificationDateKey],
                options: [.skipsHiddenFiles]) else { continue }
            for child in children where isAccountID(child.lastPathComponent) {
                let values = try? child.resourceValues(forKeys: [.isDirectoryKey, .contentModificationDateKey])
                guard values?.isDirectory == true else { continue }
                let modified = values?.contentModificationDate ?? .distantPast
                let id = child.lastPathComponent
                found[id] = max(found[id] ?? .distantPast, modified)
            }
        }
        return found
    }

    /// The organisations `account` has a folder for under Claude Desktop's data folder `root`.
    public static func organizations(account: String, in root: URL) -> [String] {
        var found: [String] = []
        for parent in accountParents {
            let dir = root.appendingPathComponent(parent, isDirectory: true)
                .appendingPathComponent(account, isDirectory: true)
            let names = (try? FileManager.default.contentsOfDirectory(atPath: dir.path)) ?? []
            for name in names where isAccountID(name) && !found.contains(name) {
                found.append(name)
            }
        }
        return found
    }

    /// Whether `name` has the shape of an account or organisation id.
    public static func isAccountID(_ name: String) -> Bool {
        let parts = name.split(separator: "-", omittingEmptySubsequences: false)
        guard parts.map(\.count) == [8, 4, 4, 4, 12] else { return false }
        return parts.allSatisfy { $0.allSatisfy(\.isHexDigit) }
    }
}

/// Watches the sessions folder for account folders and reports the ids that were not there before.
/// The host says which accounts exist.
@MainActor
public final class RightKitClaudeAccountScan {
    private var stream: RightKitFolderEventStream?
    private var known: Set<String>?
    private var scanning = false
    private var dirty = false
    private let list: @Sendable () -> Set<String>?
    private let found: (_ new: [String], _ all: [String]) -> Void

    /// `list` blocks and runs off the main thread; nil means the question was not answered.
    public init(list: @escaping @Sendable () -> Set<String>?,
                found: @escaping (_ new: [String], _ all: [String]) -> Void) {
        self.list = list
        self.found = found
    }

    public func start(sessionsFolder folder: String) {
        guard stream == nil else { return }
        stream = RightKitFolderEventStream(
            path: folder, latency: 2,
            include: { path, kind in
                let parts = path.split(separator: "/", omittingEmptySubsequences: true)
                let rootParts = folder.split(separator: "/", omittingEmptySubsequences: true)
                return parts.count == rootParts.count + 1
                    && !kind.isDisjoint(with: [.created, .removed, .renamed])
            }
        ) { [weak self] in
            self?.scan()
        }
        scan()
    }

    public func stop() {
        stream?.stop()
        stream = nil
    }

    private func scan() {
        if scanning { dirty = true; return }
        scanning = true
        let list = list
        Task { @MainActor [weak self] in
            let ids: Set<String>? = await Task.detached(priority: .utility, operation: { list() }).value
            guard let self else { return }
            self.scanning = false
            if let ids {
                let previous = self.known
                self.known = ids
                if let previous, !ids.subtracting(previous).isEmpty {
                    self.found(Array(ids.subtracting(previous)).sorted(), Array(ids).sorted())
                }
            }
            if self.dirty { self.dirty = false; self.scan() }
        }
    }
}
#endif
