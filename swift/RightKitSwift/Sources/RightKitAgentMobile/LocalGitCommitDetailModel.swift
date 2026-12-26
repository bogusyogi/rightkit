#if !os(watchOS)
import Foundation
import Observation

/// One commit's detail and its revert.
@MainActor
@Observable
public final class LocalGitCommitDetailModel {
    public private(set) var detail: LocalGitCommitDetail?
    public private(set) var error: String?
    public private(set) var didRevert = false
    public private(set) var isBusy = false

    private let root: URL
    private let sha: String
    private let git: LocalGitService

    public init(root: URL, sha: String, git: LocalGitService) {
        self.root = root
        self.sha = sha
        self.git = git
    }

    public func canRevert(authorName: String, authorEmail: String) -> Bool {
        !isBusy
            && !authorName.trimmingCharacters(in: .whitespaces).isEmpty
            && !authorEmail.trimmingCharacters(in: .whitespaces).isEmpty
    }

    public func load() async {
        isBusy = true
        defer { isBusy = false }
        do {
            detail = try await git.commitDetail(sha: sha, workspace: root)
        } catch {
            self.error = describe(error)
        }
    }

    /// `onChanged` runs after a successful revert, while the model is still busy.
    public func revert(authorName: String, authorEmail: String, then onChanged: @MainActor () async -> Void) async {
        isBusy = true
        error = nil
        defer { isBusy = false }
        do {
            try await git.revert(
                sha: sha,
                authorName: authorName.trimmingCharacters(in: .whitespaces),
                authorEmail: authorEmail.trimmingCharacters(in: .whitespaces),
                workspace: root)
            didRevert = true
            await onChanged()
        } catch {
            self.error = describe(error)
        }
    }

    private func describe(_ error: Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
    }
}
#endif
