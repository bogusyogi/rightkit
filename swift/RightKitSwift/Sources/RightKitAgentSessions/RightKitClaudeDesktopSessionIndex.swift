import Foundation

public final class RightKitClaudeDesktopSessionIndex {
    private let root: URL
    private let fileManager: FileManager

    private var resolved: [String: String] = [:]

    public init(root: URL,
         fileManager: FileManager = .default) {
        self.root = root
        self.fileManager = fileManager
    }

    public func account(forHostSession id: String) -> String? {
        if let held = resolved[id] { return held }
        guard let found = search(id) else { return nil }
        resolved[id] = found
        return found
    }

    private func search(_ id: String) -> String? {
        guard !id.isEmpty, !id.contains("/"), !id.hasPrefix(".") else { return nil }
        let file = id + ".json"

        for account in children(of: root) {
            let accountURL = root.appendingPathComponent(account)
            for project in children(of: accountURL) {
                let candidate = accountURL
                    .appendingPathComponent(project)
                    .appendingPathComponent(file)
                if fileManager.fileExists(atPath: candidate.path) { return account }
            }
        }
        return nil
    }

    private func children(of directory: URL) -> [String] {
        let names = (try? fileManager.contentsOfDirectory(atPath: directory.path)) ?? []
        return names.filter { !$0.hasPrefix(".") }.sorted()
    }
}
