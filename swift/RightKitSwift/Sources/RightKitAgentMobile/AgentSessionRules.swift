#if !os(watchOS)
import Foundation
import RightKitAgentClient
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

extension AgentConversationModel {
    /// A draft can be sent, or queued behind the running turn, once the engine is ready.
    public func canSend(_ draft: String) -> Bool {
        (state == .ready || state == .running)
            && !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
}

/// How composer text is put together before it is sent.
public enum AgentComposerText {
    /// The draft followed by the workspace paths attached to it, under the host's heading.
    public static func message(_ draft: String, attachments: [String], heading: String) -> String {
        guard !attachments.isEmpty else { return draft }
        return draft + "\n\n\(heading)\n" + attachments.map { "- \($0)" }.joined(separator: "\n")
    }

    /// Adds a line of text to a draft, or starts the draft with it.
    public static func appending(_ text: String, to draft: String) -> String {
        draft.isEmpty ? text : draft + "\n" + text
    }

    /// A model id without its provider path.
    public static func modelName(_ id: String) -> String {
        id.split(separator: "/").last.map(String.init) ?? id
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
    /// Every workspace except the one holding general chats.
    public func projects(excludingSource source: String) -> [LocalWorkspace] {
        workspaces.filter { $0.source != source }
    }

    /// The workspace a link names, by id or else by name; the general chat one is never a link target.
    public func workspace(linkedAs ref: String, excludingSource source: String) -> LocalWorkspace? {
        let candidates = projects(excludingSource: source)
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

/// The per-turn spend ceiling the person types, kept in user defaults; zero means none.
public enum AgentRunBudget {
    /// The ceiling in dollars, or nil when none is set.
    public static func ceiling(forKey key: String, defaults: UserDefaults = .standard) -> Double? {
        let stored = defaults.double(forKey: key)
        return stored > 0 ? stored : nil
    }

    public static func ceilingText(forKey key: String, defaults: UserDefaults = .standard) -> String {
        ceiling(forKey: key, defaults: defaults).map { String($0) } ?? ""
    }

    public static func setCeiling(_ text: String, forKey key: String, defaults: UserDefaults = .standard) {
        let value = Double(text.trimmingCharacters(in: .whitespaces)) ?? 0
        defaults.set(max(0, value), forKey: key)
    }
}

/// What a picked command palette result does: a prompt goes into the draft at once, an action waits for the
/// palette to close and then runs once.
public enum AgentPaletteSelection {
    public static func pick(_ kind: CommandPaletteResultKind, composer: inout String, pendingAction: inout String?) {
        switch kind {
        case .insertPrompt(let body): composer = AgentComposerText.appending(body, to: composer)
        case .action(let id): pendingAction = id
        case .navigate: break
        }
    }

    /// The action to run now that the palette has closed; nil when none was picked.
    public static func take(_ pendingAction: inout String?) -> String? {
        defer { pendingAction = nil }
        return pendingAction
    }
}
#endif
