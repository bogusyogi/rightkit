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
