import Foundation

extension WorkspaceBookmarkStore {
    /// What a root field starts with: its own text, else the current workspace, else the first offered root
    /// that is not already bookmarked.
    public func startingSelection(_ selection: String, offering roots: [String]) -> String {
        guard !ComposerSubmission.canSend(selection) else { return selection }
        return startingRoot(among: WorkspaceBookmark.unremembered(roots, in: bookmarks()))
    }
}
