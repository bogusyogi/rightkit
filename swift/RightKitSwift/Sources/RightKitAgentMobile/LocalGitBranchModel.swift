#if !os(watchOS)
import Foundation
import Observation

@MainActor
@Observable
public final class LocalGitBranchModel {
    public private(set) var status: LocalGitStatus?
    public private(set) var error: String?
    public private(set) var isBusy = false
    public private(set) var lastFetch: LocalGitFetchResult?
    public private(set) var fetchOperationId: String?
    public private(set) var fetchCancelled = false

    private let root: URL
    private let git: LocalGitService

    public init(root: URL, git: LocalGitService) {
        self.root = root
        self.git = git
    }

    public func canSwitch(to branch: String) -> Bool { !isBusy && branch != status?.branch }

    /// The checked-out branch cannot be deleted.
    public func canDelete(_ branch: String) -> Bool { branch != status?.branch }

    public func canCreateBranch(_ name: String) -> Bool {
        !isBusy && !name.trimmingCharacters(in: .whitespaces).isEmpty
    }

    /// Fetching needs a signed-in GitHub account and no fetch already under way.
    public func canFetch(isConnected: Bool) -> Bool { isConnected && fetchOperationId == nil }

    public func refresh() async {
        isBusy = true
        defer { isBusy = false }
        do {
            status = try await git.status(workspace: root)
            error = nil
        } catch {
            self.error = describe(error)
        }
    }

    public func createBranch(_ name: String) async -> Bool {
        await perform { try await git.createBranch(name, workspace: root) }
        return error == nil
    }

    public func switchBranch(_ branch: String) async {
        await perform { try await git.switchBranch(branch, workspace: root) }
    }

    public func deleteBranch(_ branch: String, force: Bool) async {
        await perform { try await git.deleteBranch(branch, force: force, workspace: root) }
    }

    public func fetch(token: @MainActor () async throws -> String) async {
        isBusy = true
        error = nil
        fetchCancelled = false
        let operationId = UUID().uuidString
        defer {
            fetchOperationId = nil
            isBusy = false
        }
        do {
            let token = try await token()
            fetchOperationId = operationId
            lastFetch = try await git.fetch(token: token, workspace: root, operationId: operationId)
            status = try await git.status(workspace: root)
        } catch {
            let message = describe(error)
            if message == "Cancelled by user." {
                fetchCancelled = true
            } else {
                self.error = message
            }
        }
    }

    public func cancelFetch(_ operationId: String) async {
        try? await git.cancel(operationId: operationId)
    }

    private func perform(_ action: @MainActor () async throws -> Void) async {
        isBusy = true
        error = nil
        defer { isBusy = false }
        do {
            try await action()
            status = try await git.status(workspace: root)
        } catch {
            self.error = describe(error)
        }
    }

    private func describe(_ error: Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
    }
}
#endif
