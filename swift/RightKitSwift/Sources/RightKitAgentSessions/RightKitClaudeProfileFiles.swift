#if os(macOS)
import CryptoKit
import Foundation

/// What a Claude Code configuration directory holds and how its credential item is named.
public enum RightKitClaudeProfileFiles {
    public struct Account: Decodable, Sendable {
        public let emailAddress: String?
        public let organizationUuid: String?
        public let accountUuid: String?
        public let organizationType: String?
    }

    public static let directoryPrefix = ".claude"
    public static let keychainService = "Claude Code-credentials"

    private static let markers = ["sessions", "projects", "settings.json", "history.jsonl", ".claude.json"]

    /// The suffix of an extra profile's directory name, such as `work` in `.claude-work`.
    public static func slug(fromDirectoryName name: String) -> String? {
        RightKitProfileNames.slug(from: name, base: directoryPrefix)
    }

    public static func isProfileDirectory(_ url: URL, fileManager: FileManager = .default) -> Bool {
        RightKitProfileNames.isProfileDirectory(url, markers: markers, fileManager: fileManager)
    }

    public static func keychainSuffix(forPath path: String) -> String {
        let digest = SHA256.hash(data: Data(path.utf8))
        return digest.map { String(format: "%02x", $0) }.joined().prefix(8).description
    }

    /// The default profile keeps its account file beside the directory, others inside it.
    public static func accountFile(configDirectory: URL, isDefault: Bool) -> URL {
        isDefault
            ? configDirectory.deletingLastPathComponent().appendingPathComponent(".claude.json")
            : configDirectory.appendingPathComponent(".claude.json")
    }

    /// The signed-in account, decoded again only when the file changed.
    public static func account(at url: URL) -> Account? { AccountFileCache.shared.account(at: url) }

    private final class AccountFileCache: @unchecked Sendable {
        static let shared = AccountFileCache()

        private struct Entry {
            let modified: Date
            let size: UInt64
            let account: Account?
        }

        private struct File: Decodable {
            let oauthAccount: Account?
        }

        private let lock = NSLock()
        private var entries: [String: Entry] = [:]

        func account(at url: URL, fileManager: FileManager = .default) -> Account? {
            guard let attributes = try? fileManager.attributesOfItem(atPath: url.path),
                  let modified = attributes[.modificationDate] as? Date
            else {
                lock.lock()
                entries.removeValue(forKey: url.path)
                lock.unlock()
                return nil
            }
            let size = (attributes[.size] as? NSNumber)?.uint64Value ?? 0

            lock.lock()
            let held = entries[url.path]
            lock.unlock()
            if let held, held.modified == modified, held.size == size { return held.account }

            let account = (try? Data(contentsOf: url))
                .flatMap { try? JSONDecoder().decode(File.self, from: $0) }?.oauthAccount

            lock.lock()
            if let held = entries[url.path], held.modified > modified {
                lock.unlock()
                return account
            }
            entries[url.path] = Entry(modified: modified, size: size, account: account)
            lock.unlock()
            return account
        }
    }
}
#endif
