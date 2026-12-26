#if !os(watchOS)
// State and rules of a screen that starts, resumes and forks on-device agent sessions.
#if os(iOS) || os(macOS)
import Foundation
import Observation
import RightKitAgentClient
import RightKitCloudProviders
import RightKitFS
import RightKitLLM

@MainActor
@Observable
public final class AgentSessionScreenModel {
    public let model: AgentConversationModel
    public let labels: AgentSessionScreenLabels
    public let trustQuestion = WorkspaceTrustQuestion()

    public var selectedAccountId: String?
    public var selectedWorkspaceId: String?
    public var activeWorkspace: LocalWorkspace?
    public var composer = ""
    public var homeDraft = ""
    public var homeVisible = true
    public var startError: String?
    public var permissionMode = AgentPermissionMode.standard.rawValue
    public var reasoningEffort = "auto"
    public var availableModels: [String] = []
    public var selectedModelId: String?
    public var isLoadingModels = false
    public var modelFetchError: String?
    public var isForking = false
    public var diffWalkthroughHunks: [LocalDiffWalkthroughHunk] = []
    public var isLoadingDiffWalkthrough = false
    public var diffWalkthroughError: String?
    var modelCatalogRequestID = UUID()
    /// What the open engine was launched with, and the count that makes an older start or resume stand down.
    @ObservationIgnored var launched: AgentLaunchedTrust?
    @ObservationIgnored var launchRevision = 0
    private var speakRepliesRevision = 0

    public init(model: AgentConversationModel, labels: AgentSessionScreenLabels) {
        self.model = model
        self.labels = labels
    }
}

extension AgentSessionScreenModel {
    public var failureMessage: String? {
        if let startError { return startError }
        if case .failed(let message) = model.state { return message }
        return nil
    }

    public var isLauncherState: Bool {
        homeVisible || model.currentSessionId == nil
    }

    public var canStart: Bool {
        if model.isTurnActive { return false }
        guard case .starting = model.state else {
            return selectedAccountId != nil && selectedModelId != nil
        }
        return false
    }

    public var canSendLauncherMessage: Bool {
        canStart && !composer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public var canSendComposer: Bool { model.canSend(composer) }

    public var canFork: Bool { model.state == .ready }

    /// A chat cannot move to another device in the middle of a turn.
    public var canMove: Bool { !model.isTurnActive }

    public var canLoadDiffWalkthrough: Bool {
        activeWorkspace != nil && !isLoadingDiffWalkthrough && !model.isTurnActive
    }

    public func canRetry(_ message: TranscriptMessage) -> Bool {
        message.role == .assistant && !model.isTurnActive
    }

    public func canEdit(_ message: TranscriptMessage) -> Bool {
        message.role == .user && !model.isTurnActive
    }

    public func canPin(_ message: TranscriptMessage) -> Bool { Self.pinnable(message) }

    /// Only what the person said can be pinned.
    static func pinnable(_ message: TranscriptMessage) -> Bool { message.role == .user }

    public var latestCompletedAssistantReply: TranscriptMessage? {
        model.messages.last {
            $0.role == .assistant
                && !$0.streaming
                && !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
    }

    public func conversationTitle(_ sessions: AgentSessionStore<TranscriptMessage, UsageState>) -> String {
        if let id = model.currentSessionId, let record = sessions.record(id: id) { return record.title }
        guard let activeWorkspace else { return labels.generalChatTitle }
        return activeWorkspace.source == labels.generalChatSource ? labels.generalChatTitle : activeWorkspace.name
    }

    /// Clears the last start failure and returns the name a fork of the open chat starts with.
    public func prepareFork(
        _ sessions: AgentSessionStore<TranscriptMessage, UsageState>, suffix: String
    ) -> String {
        startError = nil
        return conversationTitle(sessions) + suffix
    }

    public func runtimeStorageDirectory(_ workspaces: LocalWorkspaceStore) -> String? {
        activeWorkspace.map {
            workspaces.url(for: $0).appendingPathComponent(labels.runtimeDirectory).path
        }
    }

    private var speakRepliesKey: String { labels.speakRepliesKeyPrefix + (model.currentSessionId ?? "home") }

    public var speakReplies: Bool {
        get {
            _ = speakRepliesRevision
            return UserDefaults.standard.bool(forKey: speakRepliesKey)
        }
        set {
            UserDefaults.standard.set(newValue, forKey: speakRepliesKey)
            speakRepliesRevision += 1
        }
    }

    /// The reply to read aloud when a run has just finished and this chat asks for it.
    public func replyToSpeak(from old: AgentConversationModel.State, to new: AgentConversationModel.State) -> String? {
        guard old == .running, new == .ready, UserDefaults.standard.bool(forKey: speakRepliesKey) else { return nil }
        return latestCompletedAssistantReply?.text
    }

    public func resolveActivityApproval(requestID: String, choice: String) async {
        let approved =
            choice.caseInsensitiveCompare("Approve") == .orderedSame
            || choice.caseInsensitiveCompare("Allow") == .orderedSame
        await model.resolveApproval(toolCallId: requestID, approved: approved)
    }
}

// Drafts, attachments and sending.
extension AgentSessionScreenModel {
    public func loadDraft(sessionID: String, host: AgentSessionScreenHost) {
        composer = host.drafts.load(scope: host.draftScope(sessionID))
    }

    /// Run whenever the composer changes, in a task that is cancelled by the next change.
    public func composerChanged(host: AgentSessionScreenHost) async {
        guard !homeVisible, let id = model.currentSessionId else { homeDraft = composer; return }
        try? await Task.sleep(for: .milliseconds(350))
        guard !Task.isCancelled else { return }
        host.drafts.save(composer, scope: host.draftScope(id))
    }

    public func restoreToComposer(_ returns: [LocalComposerReturn], host: AgentSessionScreenHost) {
        AgentConversationModel.restore(
            returns, composer: &composer, onHome: homeVisible, currentSessionId: model.currentSessionId,
            drafts: host.drafts, scope: { host.draftScope($0) }
        )
    }

    /// Keeps the open turn safe and stops voice when the app leaves the screen.
    public func didEnterBackground(host: AgentSessionScreenHost) {
        Task { await model.didEnterBackground() }
        host.stopVoice()
    }

    /// Saves the open chat's draft, shows the launcher with its own draft and stops voice.
    public func returnHome(host: AgentSessionScreenHost) {
        if let id = model.currentSessionId, !homeVisible {
            host.drafts.save(composer, scope: host.draftScope(id))
            composer = homeDraft
        }
        homeVisible = true
        Task { await model.checkpointNow() }
        host.stopVoice()
    }

    /// Deletes a chat with its draft, closing it first when it is open, and returns it as last saved so the
    /// deletion can be undone with `AgentSessionStore.restore`. `returnHome` runs only for the open chat.
    public func deleteChat(
        _ record: AgentSessionRecord<TranscriptMessage, UsageState>,
        host: AgentSessionScreenHost, returnHome: () -> Void
    ) async -> AgentSessionRecord<TranscriptMessage, UsageState> {
        var unsent: String?
        if model.currentSessionId == record.id {
            supersedeLaunch()
            unsent = model.takeUnsent()
            await model.shutDown()
            returnHome()
        }
        host.drafts.remove(scope: host.draftScope(record.id))
        // A message that had not started stays as the chat's draft, so undoing the delete brings it back.
        if let unsent { host.drafts.save(unsent, scope: host.draftScope(record.id)) }
        let deleted = host.sessions.record(id: record.id) ?? record
        host.sessions.delete(id: record.id)
        return deleted
    }

    private func materialize(
        _ files: [(filename: String, data: Data)], host: AgentSessionScreenHost
    ) throws -> [String] {
        guard let activeWorkspace else { return [] }
        return try AgentAttachmentImport.write(
            files,
            workspace: host.workspaces.url(for: activeWorkspace),
            directory: labels.attachmentsDirectory,
            tooMany: labels.tooManyAttachments
        )
    }

    public func sendComposer(
        attachments files: [(filename: String, data: Data)], host: AgentSessionScreenHost, accepted: () -> Void
    ) {
        guard canSendComposer else { return }
        do {
            let attachments = try materialize(files, host: host)
            let text = AgentComposerText.message(composer, attachments: attachments, heading: labels.attachmentsHeading)
            composer = ""
            accepted()
            if let id = model.currentSessionId { host.drafts.remove(scope: host.draftScope(id)) }
            Task { await model.send(text, continuedProcessing: host.continuedProcessing) }
        } catch {
            startError = labels.attachFailed(error.localizedDescription)
        }
    }

    /// Leaves the launcher and returns the draft to send, or nil when nothing can start.
    public func beginLauncherMessage() -> String? {
        guard canSendLauncherMessage else { return nil }
        let initialMessage = composer
        homeDraft = ""
        homeVisible = false
        return initialMessage
    }

    /// Starts a session and sends the draft `beginLauncherMessage` returned.
    public func finishLauncherMessage(
        _ initialMessage: String, host: AgentSessionScreenHost,
        attachments files: () -> [(filename: String, data: Data)], accepted: () -> Void
    ) async {
        let created = await startSession(host: host)
        guard let created, model.currentSessionId == created else {
            // It did not open, or another chat took its place: the words also wait on the launcher.
            if isLauncherState {
                composer = Self.keeping(initialMessage, ahead: composer)
                homeDraft = composer
            } else {
                homeDraft = Self.keeping(initialMessage, ahead: homeDraft)
            }
            return
        }
        /// The words wait in the chat that was created. Whatever was typed meanwhile is newer and follows them.
        func keep() {
            let scope = host.draftScope(created)
            // From the launcher the composer is the launcher's; this chat's newer text is then its draft.
            let kept = Self.keeping(initialMessage, ahead: homeVisible ? host.drafts.load(scope: scope) : composer)
            host.drafts.save(kept, scope: scope)
            if !homeVisible { composer = kept }
        }
        guard model.state == .ready || model.state == .running else { return keep() }
        do {
            let attachments = try materialize(files(), host: host)
            let message = AgentComposerText.message(
                initialMessage, attachments: attachments, heading: labels.attachmentsHeading
            )
            // Text typed while the chat opened stays.
            if composer == initialMessage { composer = "" }
            accepted()
            await model.send(message, continuedProcessing: host.continuedProcessing)
        } catch {
            keep()
            startError = labels.attachFailed(error.localizedDescription)
        }
    }

    /// `old` ahead of what was typed since. Text that is `old`, or goes on from it, is left as it is.
    private static func keeping(_ old: String, ahead newer: String) -> String {
        if newer.isEmpty { return old }
        let goesOn = newer.hasPrefix(old) && newer.dropFirst(old.count).first?.isWhitespace != false
        return goesOn ? newer : old + "\n" + newer
    }

    public func exportTranscript(
        _ format: TranscriptExportFormat, exporter: TranscriptExporter, host: AgentSessionScreenHost
    ) -> URL? {
        do {
            let title = host.sessions.sessions.first(where: { $0.id == model.currentSessionId })?.title
            return try exporter.write(
                messages: model.messages,
                format: format,
                sessionId: model.currentSessionId,
                title: title
            )
        } catch {
            startError = labels.exportFailed(error.localizedDescription)
            return nil
        }
    }
}

extension AgentSessionScreenModel {
    public var canChooseModel: Bool { selectedAccountId != nil && !isLoadingModels }

    /// What the launcher reports: a failed start first, then a failed model list.
    public var launcherFailureMessage: String? { failureMessage ?? modelFetchError }

    public func canReadReply(whileReading isReading: Bool) -> Bool {
        latestCompletedAssistantReply != nil && !isReading
    }

    /// The open workspace when it is a project, not the folder general chat keeps.
    public var activeProject: LocalWorkspace? {
        activeWorkspace.flatMap { $0.source == labels.generalChatSource ? nil : $0 }
    }
}
#endif
#endif
