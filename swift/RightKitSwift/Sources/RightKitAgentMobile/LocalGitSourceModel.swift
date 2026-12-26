#if !os(watchOS)
import Foundation
import Observation

@MainActor
@Observable
public final class LocalGitSourceModel {
    public enum LargeFileOutcome: Equatable, Sendable {
        case tracked(count: Int)
        case hydrated(count: Int)
    }

    public struct DiscardPreview: Equatable, Sendable {
        public static let excerptLimit = 600

        public let path: String
        public let text: String

        /// The start of the changes a discard would lose; nil when there is no text to show.
        public var excerpt: String? { text.isEmpty ? nil : String(text.prefix(Self.excerptLimit)) }
    }

    public private(set) var status: LocalGitStatus?
    public private(set) var error: String?
    public private(set) var isBusy = false
    public private(set) var diff = ""
    public private(set) var lfsPointers: [LocalGitLFSPointer] = []
    public private(set) var lfsCandidates: [LocalGitLFSCandidate] = []
    public private(set) var lfsOutcome: LargeFileOutcome?
    public private(set) var discardPreview: DiscardPreview?

    private let root: URL
    private let git: LocalGitService

    public init(root: URL, git: LocalGitService) {
        self.root = root
        self.git = git
    }

    public func canCreateBranch(_ name: String) -> Bool {
        !name.trimmingCharacters(in: .whitespaces).isEmpty
    }

    public func canPush(isConnected: Bool) -> Bool { isConnected }

    public func canHydrateLFS(isConnected: Bool) -> Bool { isConnected }

    /// A pull request needs a branch to come from and a signed-in GitHub account.
    public func canOpenPullRequest(isConnected: Bool) -> Bool { isConnected && status?.branch != nil }

    public func canClone(remoteURL: String, isConnected: Bool) -> Bool {
        isConnected && !remoteURL.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public func refresh() async {
        isBusy = true
        defer { isBusy = false }
        do {
            status = try await git.status(workspace: root)
            try await refreshLFS()
            error = nil
        } catch {
            status = nil
            self.error = describe(error)
        }
    }

    public func trackLFS(_ candidate: LocalGitLFSCandidate) async {
        await perform {
            let result = try await git.lfsTrack(
                paths: [candidate.path],
                maxBytes: candidate.size,
                workspace: root
            )
            lfsOutcome = .tracked(count: result.tracked.count)
        }
    }

    public func hydrateLFS(
        _ pointer: LocalGitLFSPointer, failureMessage: String, token: @MainActor () async throws -> String
    ) async {
        await perform {
            let token = try await token()
            let result = try await git.lfsFetch(
                paths: [pointer.path],
                maxBytes: pointer.size,
                token: token,
                workspace: root
            )
            guard result.fetched else {
                throw LocalGitService.Failure.runtime(
                    result.objects.first?.error ?? failureMessage
                )
            }
            lfsOutcome = .hydrated(count: result.hydratedCount)
        }
    }

    public func stage(_ path: String) async {
        await perform { try await git.stage(paths: [path], workspace: root) }
    }

    public func unstage(_ path: String) async {
        await perform { try await git.unstage(paths: [path], workspace: root) }
    }

    public func loadDiscardPreview(_ path: String) async {
        isBusy = true
        error = nil
        defer { isBusy = false }
        do {
            let all = try await git.diff(workspace: root)
            let text = LocalGitHunks.split(diff: all, path: path).map(\.patch).joined()
            discardPreview = DiscardPreview(path: path, text: text)
        } catch {
            self.error = describe(error)
        }
    }

    public func clearDiscardPreview() {
        discardPreview = nil
    }

    public func discard(_ path: String) async {
        await perform { try await git.discard(paths: [path], workspace: root) }
    }

    public func stageHunk(_ path: String, _ hunk: LocalGitHunk) async {
        await perform { try await git.stageHunk(path: path, patch: hunk.patch, workspace: root) }
        if error == nil { diff = (try? await git.diff(workspace: root)) ?? diff }
    }

    public func sync(token: @MainActor () async throws -> String, run: @MainActor (String) async -> Void) async {
        do {
            let token = try await token()
            await run(token)
        } catch {
            self.error = describe(error)
        }
        await refresh()
    }

    public func commit(message: String, authorName: String, authorEmail: String) async -> Bool {
        await perform {
            try await git.commit(
                message: message,
                authorName: authorName,
                authorEmail: authorEmail,
                workspace: root
            )
        }
        return error == nil
    }

    public func pull(token: @MainActor () async throws -> String) async {
        await perform {
            let token = try await token()
            try await git.pull(workspace: root, token: token)
        }
        await refresh()
    }

    public func push(token: @MainActor () async throws -> String) async {
        await perform {
            let token = try await token()
            try await git.push(workspace: root, token: token)
        }
    }

    public func createBranch(_ name: String) async -> Bool {
        await perform { try await git.createBranch(name, workspace: root) }
        return error == nil
    }

    public func switchBranch(_ branch: String) async {
        guard branch != status?.branch else { return }
        await perform { try await git.switchBranch(branch, workspace: root) }
    }

    public func clone(remoteURL: String, token: @MainActor () async throws -> String) async -> Bool {
        isBusy = true
        error = nil
        defer { isBusy = false }
        do {
            let token = try await token()
            status = try await git.clone(remoteURL: remoteURL, token: token, workspace: root)
            return true
        } catch {
            self.error = describe(error)
            return false
        }
    }

    public func loadDiff() async -> Bool {
        isBusy = true
        error = nil
        defer { isBusy = false }
        do {
            diff = try await git.diff(workspace: root)
            return true
        } catch {
            self.error = describe(error)
            return false
        }
    }

    private func perform(_ action: @MainActor () async throws -> Void) async {
        isBusy = true
        error = nil
        defer { isBusy = false }
        do {
            try await action()
            status = try await git.status(workspace: root)
            try await refreshLFS()
        } catch {
            self.error = describe(error)
        }
    }

    private func refreshLFS() async throws {
        async let scan = git.lfsScan(workspace: root)
        async let candidates = git.lfsCandidates(workspace: root)
        let (scanResult, candidateResult) = try await (scan, candidates)
        lfsPointers = scanResult.pointers
        lfsCandidates = candidateResult.candidates
    }

    private func describe(_ error: Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
    }
}
#endif
