import Foundation
import RightKitFS
import RightKitStore

extension AgentConversationModel {
    /// Puts returned instructions back in their session's draft, and in the composer when that session is shown.
    public static func restore(
        _ returns: [LocalComposerReturn], composer: inout String, onHome: Bool, currentSessionId: String?,
        drafts: ComposerDraftStore, scope: (String) -> ComposerDraftScope
    ) {
        for item in returns {
            let sessionId = item.origin?.sessionId
            let visible = sessionId == nil || (!onHome && sessionId == currentSessionId)
            let draftScope = sessionId.map { scope($0) }
            let current = visible ? composer : draftScope.map { drafts.load(scope: $0) } ?? ""
            let joined = current.isEmpty ? item.text : current + "\n" + item.text
            if visible { composer = joined }
            guard let draftScope else { continue }
            drafts.save(joined, scope: draftScope)
            if drafts.load(scope: draftScope) == joined {
                item.origin?.discard(item.id)
            } else {
                item.origin?.set(.steer, for: [item.id])
            }
        }
    }
}

/// Copies files attached to a message into the workspace and returns their workspace-relative paths.
public enum AgentAttachmentImport {
    public static let limit = 10

    public static func write(
        _ files: [(filename: String, data: Data)], workspace root: URL, directory relative: String,
        tooMany: String
    ) throws -> [String] {
        guard files.count <= limit else {
            throw CocoaError(.validationMultipleErrors, userInfo: [NSLocalizedDescriptionKey: tooMany])
        }
        let directory = root.appendingPathComponent(relative, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        var imported: [String] = []
        for file in files {
            let cleanName = file.filename
                .replacingOccurrences(of: "[^A-Za-z0-9._-]", with: "-", options: .regularExpression)
            let name = "\(UUID().uuidString.prefix(8))-\(cleanName)"
            var options: Data.WritingOptions = [.atomic]
            #if !os(macOS)
            options.insert(.completeFileProtection)
            #endif
            try file.data.write(to: directory.appendingPathComponent(name), options: options)
            imported.append("\(relative)/\(name)")
        }
        return imported
    }
}

extension LocalWorkspaceStore {
    /// The workspace a link names, by id or else by name; the general chat one is never a link target.
    public func workspace(linkedAs ref: String, excludingSource source: String) -> LocalWorkspace? {
        let candidates = workspaces.filter { $0.source != source }
        return candidates.first { $0.id == ref }
            ?? candidates.first { $0.name.caseInsensitiveCompare(ref) == .orderedSame }
    }

    /// The workspace holding chats that have no project, made on first use.
    public func generalWorkspace(named name: String, source: String) -> LocalWorkspace? {
        if let existing = workspaces.first(where: { $0.source == source }) { return existing }
        guard let created = create(named: name) else { return nil }
        setSource(source, for: created)
        return workspaces.first { $0.id == created.id }
    }
}
