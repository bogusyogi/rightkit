#if !os(watchOS)
import Foundation
import Observation

@MainActor
@Observable
public final class LocalGitHistoryModel {
    public enum Section: Sendable {
        case history, stash, tags
    }

    public private(set) var commits: [LocalGitCommit] = []
    public private(set) var hasMore = false
    public private(set) var stashes: [LocalGitStash] = []
    public private(set) var tags: [LocalGitTag] = []
    public private(set) var error: String?
    public private(set) var pushedTag: String?
    public private(set) var isBusy = false

    private let root: URL
    private let git: LocalGitService
    private let pageSize: Int

    public init(root: URL, git: LocalGitService, pageSize: Int = 30) {
        self.root = root
        self.git = git
        self.pageSize = pageSize
    }

    public func canPushTag(isConnected: Bool) -> Bool { !isBusy && isConnected }

    public func reload(_ section: Section) async {
        isBusy = true
        error = nil
        defer { isBusy = false }
        do {
            switch section {
            case .history:
                let page = try await git.log(skip: 0, limit: pageSize, workspace: root)
                commits = page.commits
                hasMore = page.hasMore
            case .stash:
                stashes = try await git.stashList(workspace: root)
            case .tags:
                tags = try await git.tags(workspace: root)
            }
        } catch {
            self.error = describe(error)
        }
    }

    public func loadMore() async {
        isBusy = true
        error = nil
        defer { isBusy = false }
        do {
            let page = try await git.log(skip: commits.count, limit: pageSize, workspace: root)
            commits.append(contentsOf: page.commits)
            hasMore = page.hasMore
        } catch {
            self.error = describe(error)
        }
    }

    public func createStash(
        message: String, authorName: String, authorEmail: String, then section: Section
    ) async -> Bool {
        let message = message.trimmingCharacters(in: .whitespacesAndNewlines)
        return await perform(then: section) {
            try await git.stashCreate(
                message: message.isEmpty ? nil : message,
                authorName: authorName.trimmingCharacters(in: .whitespaces),
                authorEmail: authorEmail.trimmingCharacters(in: .whitespaces),
                workspace: root)
        }
    }

    public func applyStash(_ index: Int, then section: Section) async {
        _ = await perform(then: section) { try await git.stashApply(index: index, workspace: root) }
    }

    public func dropStash(_ index: Int, then section: Section) async {
        _ = await perform(then: section) { try await git.stashDrop(index: index, workspace: root) }
    }

    public func createTag(
        name: String, message: String, authorName: String, authorEmail: String, then section: Section
    ) async -> Bool {
        let name = name.trimmingCharacters(in: .whitespaces)
        let message = message.trimmingCharacters(in: .whitespacesAndNewlines)
        return await perform(then: section) {
            try await git.createTag(
                name,
                message: message.isEmpty ? nil : message,
                authorName: message.isEmpty ? nil : authorName.trimmingCharacters(in: .whitespaces),
                authorEmail: message.isEmpty ? nil : authorEmail.trimmingCharacters(in: .whitespaces),
                workspace: root)
        }
    }

    public func deleteTag(_ name: String, then section: Section) async {
        _ = await perform(then: section) { try await git.deleteTag(name, workspace: root) }
    }

    public func pushTag(_ name: String, then section: Section, token: @MainActor () async throws -> String) async {
        _ = await perform(then: section) {
            let token = try await token()
            try await git.pushTag(name, token: token, workspace: root)
            pushedTag = name
        }
    }

    private func perform(then section: Section, _ action: @MainActor () async throws -> Void) async -> Bool {
        isBusy = true
        error = nil
        pushedTag = nil
        var succeeded = false
        do {
            try await action()
            succeeded = true
        } catch {
            self.error = describe(error)
        }
        isBusy = false
        await reload(section)
        return succeeded
    }

    private func describe(_ error: Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
    }
}
#endif
