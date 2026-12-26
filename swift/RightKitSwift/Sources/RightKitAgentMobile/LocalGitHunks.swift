#if !os(watchOS)
import Foundation

public struct LocalGitHunk: Identifiable, Equatable {
    public let index: Int
    public let header: String
    public let patch: String
    public var id: Int { index }
}

public enum LocalGitHunks {
    public static func split(diff: String, path: String) -> [LocalGitHunk] {
        var lines = diff.components(separatedBy: "\n")
        if lines.last == "" { lines.removeLast() }

        guard let section = fileSection(in: lines, path: path) else { return [] }
        if section.contains(where: { $0.hasPrefix("Binary files ") || $0 == "GIT binary patch" }) {
            return []
        }

        var fileHeader: [String] = []
        var bodies: [[String]] = []
        for line in section {
            if line.hasPrefix("@@") {
                bodies.append([line])
            } else if bodies.isEmpty {
                fileHeader.append(line)
            } else {
                bodies[bodies.count - 1].append(line)
            }
        }

        return bodies.enumerated().map { offset, body in
            let patch = (fileHeader + body).joined(separator: "\n") + "\n"
            return LocalGitHunk(index: offset, header: body[0], patch: patch)
        }
    }

    private static func fileSection(in lines: [String], path: String) -> [String]? {
        let marker = "diff --git a/\(path) b/\(path)"
        var section: [String] = []
        var inSection = false
        for line in lines {
            if line.hasPrefix("diff --git ") {
                if inSection { break }
                if line == marker { inSection = true; section.append(line) }
                continue
            }
            if inSection { section.append(line) }
        }
        return inSection ? section : nil
    }
}

extension Array where Element == LocalGitStatus.Entry {
    /// Files with changes not yet staged; only these offer hunk staging.
    public var withUnstagedChanges: [Element] { filter { $0.worktree != nil } }
}
#endif
