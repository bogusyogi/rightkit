import Foundation

public struct RightKitLauncherApp: Equatable, Sendable {
    public let name: String
    public let url: URL
    public let lowered: [Character]

    public init(name: String, url: URL) {
        self.name = name
        self.url = url
        self.lowered = Array(name.lowercased())
    }
}

@MainActor
public final class RightKitAppIndex {
    public private(set) var apps: [RightKitLauncherApp] = []
    public private(set) var loaded = false
    private var scanning = false
    public var onUpdate: (() -> Void)?

    private let roots: [URL]

    public init(roots: [URL]) {
        self.roots = roots
    }

    public func refresh() {
        guard !scanning else { return }
        scanning = true
        let roots = self.roots
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let found = Self.scan(roots)
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.scanning = false
                self.loaded = true
                if found != self.apps {
                    self.apps = found
                    self.onUpdate?()
                }
            }
        }
    }

    nonisolated private static func scan(_ roots: [URL]) -> [RightKitLauncherApp] {
        let fm = FileManager.default
        var seen = Set<String>()
        var result: [RightKitLauncherApp] = []
        func add(_ url: URL) {
            let path = url.resolvingSymlinksInPath().path
            guard seen.insert(path).inserted else { return }
            result.append(RightKitLauncherApp(name: url.deletingPathExtension().lastPathComponent, url: url))
        }
        for root in roots {
            guard let entries = try? fm.contentsOfDirectory(
                at: root, includingPropertiesForKeys: [.isDirectoryKey],
                options: [.skipsHiddenFiles]) else { continue }
            for entry in entries {
                if entry.pathExtension == "app" {
                    add(entry)
                } else if (try? entry.resourceValues(forKeys: [.isDirectoryKey]))?.isDirectory == true {
                    let inner = (try? fm.contentsOfDirectory(
                        at: entry, includingPropertiesForKeys: nil,
                        options: [.skipsHiddenFiles])) ?? []
                    for app in inner where app.pathExtension == "app" { add(app) }
                }
            }
        }
        return result.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }

    public func matches(_ query: String, limit: Int, bonus: (RightKitLauncherApp) -> Int) -> [RightKitLauncherApp] {
        let q = Array(query.lowercased().filter { !$0.isWhitespace })
        guard !q.isEmpty else { return [] }
        var scored: [(app: RightKitLauncherApp, score: Int)] = []
        for app in apps {
            if let value = RightKitAppIndex.score(q, app.lowered) {
                scored.append((app, value + bonus(app)))
            }
        }
        scored.sort { $0.score != $1.score ? $0.score > $1.score : $0.app.name.count < $1.app.name.count }
        return scored.prefix(limit).map(\.app)
    }

    public nonisolated static func score(_ query: String, _ name: String) -> Int? {
        score(Array(query.lowercased().filter { !$0.isWhitespace }), Array(name.lowercased()))
    }

    public nonisolated static func score(_ q: [Character], _ n: [Character]) -> Int? {
        guard !q.isEmpty else { return nil }
        var qi = 0
        var score = 0
        var previous = -2
        for (i, c) in n.enumerated() where qi < q.count && c == q[qi] {
            score += 10
            if i == previous + 1 { score += 15 }
            if i == 0 || !n[i - 1].isLetter && !n[i - 1].isNumber { score += 25 }
            previous = i
            qi += 1
        }
        guard qi == q.count else { return nil }
        if n.starts(with: q) { score += 200 }
        else if contains(n, q) { score += 80 }
        return score - (n.count - q.count)
    }

    nonisolated private static func contains(_ haystack: [Character], _ needle: [Character]) -> Bool {
        guard needle.count <= haystack.count else { return false }
        let last = haystack.count - needle.count
        var start = 0
        while start <= last {
            if haystack[start] == needle[0] {
                var k = 1
                while k < needle.count && haystack[start + k] == needle[k] { k += 1 }
                if k == needle.count { return true }
            }
            start += 1
        }
        return false
    }
}
