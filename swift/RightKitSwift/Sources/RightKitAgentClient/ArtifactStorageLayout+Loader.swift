#if !os(watchOS)
import Foundation

extension ArtifactStorageLayout {
    /// Reads saved artifact contents from `workspace`; nil when there is no workspace to read.
    public static func contentLoader(in workspace: URL?, directory: String) -> ((ArtifactRecord) -> String?)? {
        guard let workspace else { return nil }
        return { record in content(in: workspace, directory: directory, id: record.id) }
    }
}
#endif
