import Foundation

/// Copies a picked file into app storage, where it outlives the picker's security scope.
public enum ProtectedFileImport {
    public static func copy(_ url: URL, into directory: URL, fileManager: FileManager = .default) throws -> URL {
        let accessed = url.startAccessingSecurityScopedResource()
        defer { if accessed { url.stopAccessingSecurityScopedResource() } }
        #if os(iOS) || os(watchOS)
        let attributes: [FileAttributeKey: Any] =
            [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication]
        #else
        let attributes: [FileAttributeKey: Any] = [:]
        #endif
        try fileManager.createDirectory(at: directory, withIntermediateDirectories: true, attributes: attributes)
        let destination = directory.appendingPathComponent("\(UUID().uuidString)-\(url.lastPathComponent)")
        try fileManager.copyItem(at: url, to: destination)
        try? fileManager.setAttributes(attributes, ofItemAtPath: destination.path)
        return destination
    }
}
