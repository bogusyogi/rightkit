#if !os(watchOS)
import Foundation

public enum LocalGitAuthor {
    /// Both halves of a commit identity are filled in.
    public static func isReady(name: String, email: String) -> Bool {
        !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !email.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
}

extension LocalGitSourceModel {
    public func canCommit(message: String, authorName: String, authorEmail: String) -> Bool {
        !isBusy && status?.entries.contains(where: { $0.index != nil }) == true
            && !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && LocalGitAuthor.isReady(name: authorName, email: authorEmail)
    }
}

extension LocalGitHistoryModel {
    /// A tag needs a name; one with a message is annotated and needs an author too.
    public func canCreateTag(name: String, message: String, authorName: String, authorEmail: String) -> Bool {
        !isBusy && !name.trimmingCharacters(in: .whitespaces).isEmpty
            && (message.isEmpty || LocalGitAuthor.isReady(name: authorName, email: authorEmail))
    }
}

extension LocalGitHistoryModel {
    /// A stash records who made it, so it needs an author.
    public func canStash(authorName: String, authorEmail: String) -> Bool {
        !isBusy && LocalGitAuthor.isReady(name: authorName, email: authorEmail)
    }

    public var showsNoCommits: Bool { commits.isEmpty && !isBusy && error == nil }
    public var showsNoStashes: Bool { stashes.isEmpty && !isBusy }
    public var showsNoTags: Bool { tags.isEmpty && !isBusy }
}
#endif
