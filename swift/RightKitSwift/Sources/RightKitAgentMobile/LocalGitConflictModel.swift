#if !os(watchOS)
import Foundation
import Observation

@MainActor
@Observable
public final class LocalGitConflictModel {
    public enum Outcome: Equatable, Sendable {
        case upToDate
        case fastForward
        case merged(sha: String?)
        case rebased
        case conflicted(count: Int)
        case mergeCompleted
        case aborted
    }

    public enum Resolution: Equatable, Sendable {
        case ours
        case theirs
        case manual(String)
    }

    public private(set) var conflictState: LocalGitConflictState?
    public private(set) var outcome: Outcome?
    public private(set) var error: String?
    public private(set) var isBusy = false

    private let root: URL
    private let git: LocalGitService

    public init(root: URL, git: LocalGitService) {
        self.root = root
        self.git = git
    }

    private var operation: LocalGitOperation? { conflictState.flatMap { LocalGitOperation(rawValue: $0.state) } }
    public var inProgress: Bool { operation != nil }
    public var isRebasing: Bool { operation == .rebase }
    public var conflictsRemain: Bool { !(conflictState?.conflicts.isEmpty ?? true) }

    /// Whether a merge of `branch`, or a rebase onto it, can start.
    public func canStart(branch: String, authorName: String, authorEmail: String) -> Bool {
        !isBusy && !inProgress && !branch.isEmpty && LocalGitAuthor.isReady(name: authorName, email: authorEmail)
    }

    public func canContinue(authorName: String, authorEmail: String) -> Bool {
        !isBusy && !conflictsRemain && LocalGitAuthor.isReady(name: authorName, email: authorEmail)
    }

    /// The branch a merge picker shows: the chosen one, else the first other branch.
    public static func startingBranch(_ chosen: String, status: LocalGitStatus) -> String {
        chosen.isEmpty ? status.otherBranches.first ?? "" : chosen
    }

    public func resolve(_ conflict: LocalGitConflict, _ resolution: Resolution) async -> Bool {
        switch resolution {
        case .ours: return await resolve(conflict, resolution: "ours", content: nil)
        case .theirs: return await resolve(conflict, resolution: "theirs", content: nil)
        case .manual(let text): return await resolve(conflict, resolution: "manual", content: text)
        }
    }

    public func load() async {
        do {
            conflictState = try await git.conflicts(workspace: root)
        } catch {
            self.error = describe(error)
        }
    }

    public func merge(branch: String, authorName: String, authorEmail: String) async {
        await perform {
            let result = try await git.merge(
                branch: branch,
                authorName: trimmed(authorName),
                authorEmail: trimmed(authorEmail),
                workspace: root)
            report(result)
        }
    }

    public func rebase(onto branch: String, authorName: String, authorEmail: String) async {
        await perform {
            let result = try await git.rebase(
                onto: branch,
                authorName: trimmed(authorName),
                authorEmail: trimmed(authorEmail),
                workspace: root)
            report(result)
        }
    }

    public func continueOperation(authorName: String, authorEmail: String) async {
        let name = trimmed(authorName)
        let email = trimmed(authorEmail)
        await perform {
            if isRebasing {
                report(try await git.rebaseContinue(authorName: name, authorEmail: email, workspace: root))
            } else {
                try await git.mergeContinue(authorName: name, authorEmail: email, workspace: root)
                outcome = .mergeCompleted
            }
        }
    }

    public func abort() async {
        let wasRebasing = isRebasing
        await perform {
            if wasRebasing {
                try await git.rebaseAbort(workspace: root)
            } else {
                try await git.mergeAbort(workspace: root)
            }
            outcome = .aborted
        }
    }

    public func resolve(_ conflict: LocalGitConflict, resolution: String, content: String?) async -> Bool {
        await perform {
            try await git.resolve(
                path: conflict.path, resolution: resolution, content: content, workspace: root)
        }
        return error == nil
    }

    private func perform(_ action: @MainActor () async throws -> Void) async {
        isBusy = true
        error = nil
        outcome = nil
        defer { isBusy = false }
        do {
            try await action()
        } catch {
            self.error = describe(error)
        }
        await load()
    }

    private func report(_ result: LocalGitMergeResult) {
        switch result.state {
        case "upToDate": outcome = .upToDate
        case "fastForward": outcome = .fastForward
        case "merged": outcome = .merged(sha: result.sha)
        case "rebased": outcome = .rebased
        case "conflicted": outcome = .conflicted(count: result.conflicts?.count ?? 0)
        default: outcome = nil
        }
    }

    private func trimmed(_ value: String) -> String {
        value.trimmingCharacters(in: .whitespaces)
    }

    private func describe(_ error: Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
    }
}

extension LocalGitConflict {
    /// A binary file takes one side whole.
    public var allowsManualResolution: Bool { !binary }

    /// What a manual resolution starts from.
    public var manualStartText: String { ours ?? "" }
}
#endif
