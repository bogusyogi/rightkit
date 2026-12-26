#if !os(watchOS)
// What a session screen does when its conversation, composer or dictation changes.
#if os(iOS)
import RightKitAgentClient
import RightKitLiveActivity
import RightKitSpeech
import SwiftUI

extension AgentSessionScreenModel {
    /// Sends the open conversation's messages and whether it is running to the host's Live Activity.
    public typealias ActivityPublisher = (SessionActivityAdapter, [TranscriptMessage], Bool) -> Void

    /// Moves the Live Activity to the conversation now open and loads that conversation's draft.
    public func conversationChanged(
        activity: SessionActivitySlot, host: AgentSessionScreenHost,
        attach: (SessionActivityAdapter) -> AnyObject, publish: ActivityPublisher
    ) {
        AgentSessionScreenRules.conversationChanged(
            to: model.currentSessionId,
            rebind: {
                activity.rebind(to: $0, responder: { [weak self] requestID, choice in
                    await self?.resolveActivityApproval(requestID: requestID, choice: choice)
                }, attach: attach)
            },
            loadDraft: { loadDraft(sessionID: $0, host: host) },
            publish: { publishActivity(activity, publish: publish) }
        )
    }

    public func publishActivity(_ activity: SessionActivitySlot, publish: ActivityPublisher) {
        guard let adapter = activity.adapter else { return }
        publish(adapter, model.messages, AgentSessionScreenRules.isActivityBusy(model.state))
    }

    /// Puts back what the engine returned to the composer, if anything.
    public func takeComposerReturns(host: AgentSessionScreenHost) {
        guard !model.composerReturns.isEmpty else { return }
        restoreToComposer(model.takeComposerReturns(), host: host)
    }
}

private struct AgentSessionScreenObservers: ViewModifier {
    let session: AgentSessionScreenModel
    let host: AgentSessionScreenHost
    let activity: SessionActivitySlot
    let transcript: String
    let dictationBase: () -> String
    let attach: (SessionActivityAdapter) -> AnyObject
    let publish: AgentSessionScreenModel.ActivityPublisher
    let speak: (String) -> Void

    func body(content: Content) -> some View {
        content
            .task(id: session.model.currentSessionId) {
                session.conversationChanged(activity: activity, host: host, attach: attach, publish: publish)
            }
            .task(id: session.composer) { await session.composerChanged(host: host) }
            .onChange(of: transcript) { _, transcript in
                session.composer = Dictation.draft(base: dictationBase(), transcript: transcript)
            }
            .onChange(of: session.model.composerReturns) { _, _ in session.takeComposerReturns(host: host) }
            .onChange(of: session.model.messages) { _, _ in session.publishActivity(activity, publish: publish) }
            .onChange(of: session.model.state) { _, _ in session.publishActivity(activity, publish: publish) }
            .onChange(of: session.isLauncherState, initial: true) { _, launcher in
                session.model.isSessionOnScreen = !launcher
            }
            .onChange(of: session.model.state) { old, new in
                if let reply = session.replyToSpeak(from: old, to: new) { speak(reply) }
            }
    }
}

extension View {
    /// Keeps drafts, dictation, the Live Activity and spoken replies in step with `session`.
    public func observesAgentSession(
        _ session: AgentSessionScreenModel,
        host: AgentSessionScreenHost,
        activity: SessionActivitySlot,
        transcript: String,
        dictationBase: @escaping () -> String,
        attach: @escaping (SessionActivityAdapter) -> AnyObject,
        publish: @escaping AgentSessionScreenModel.ActivityPublisher,
        speak: @escaping (String) -> Void
    ) -> some View {
        modifier(AgentSessionScreenObservers(
            session: session, host: host, activity: activity, transcript: transcript,
            dictationBase: dictationBase, attach: attach, publish: publish, speak: speak
        ))
    }
}
#endif
#endif
