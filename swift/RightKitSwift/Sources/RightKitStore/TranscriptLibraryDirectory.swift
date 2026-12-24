import Foundation

extension TranscriptLibraryConfiguration {
    /// The folder `name` in Application Support, or in the temporary directory on a system that
    /// reports no Application Support.
    public static func directory(named name: String) -> URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return base.appendingPathComponent(name, isDirectory: true)
    }
}
