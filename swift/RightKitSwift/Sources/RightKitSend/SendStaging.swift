import Foundation

/// Temporary copies of picked files, held until the user has decided what to do
/// with them.
public enum SendStaging {
    public static let folderPrefix = "SendStaging-"

    /// Copy a picked file out of its security scope so it can be handled after
    /// the user chooses. The original name is kept.
    public static func stage(_ url: URL) -> URL? {
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("\(folderPrefix)\(UUID().uuidString)", isDirectory: true)
        let destination = folder.appendingPathComponent(url.lastPathComponent)
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try FileManager.default.copyItem(at: url, to: destination)
            return destination
        } catch {
            return nil
        }
    }

    /// Removes one staged copy. If it was the only thing in its own
    /// `SendStaging-<uuid>` folder directly under the temp directory, that
    /// folder goes too. Any other path, or a folder that still has contents,
    /// is left alone.
    public static func remove(_ url: URL) {
        let fileManager = FileManager.default
        try? fileManager.removeItem(at: url)
        let parent = url.deletingLastPathComponent().resolvingSymlinksInPath().standardizedFileURL
        let tempRoot = fileManager.temporaryDirectory.resolvingSymlinksInPath().standardizedFileURL
        func normalized(_ folder: URL) -> String {
            folder.path.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        }
        guard parent.lastPathComponent.hasPrefix(folderPrefix),
              normalized(parent.deletingLastPathComponent()) == normalized(tempRoot),
              (try? fileManager.contentsOfDirectory(atPath: parent.path))?.isEmpty == true
        else { return }
        try? fileManager.removeItem(at: parent)
    }
}
