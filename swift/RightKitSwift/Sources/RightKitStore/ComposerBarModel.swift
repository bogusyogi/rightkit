import Foundation
import Observation

/// One composer's draft: restore, debounced save, insertion and submission.
@MainActor
@Observable
public final class ComposerBarModel {
    public var draft = ""
    public private(set) var isSubmitting = false
    public private(set) var error: String?

    @ObservationIgnored private var isLoaded = false
    @ObservationIgnored private let store: ComposerDraftStore

    public init(store: ComposerDraftStore) {
        self.store = store
    }

    public var canSend: Bool {
        ComposerSubmission.canSend(draft, isBusy: isSubmitting)
    }

    public func restore(scope: ComposerDraftScope) {
        isLoaded = false
        draft = store.load(scope: scope)
        isLoaded = true
    }

    public func saveAfterPause(scope: ComposerDraftScope, delay: Duration = .milliseconds(350)) async {
        guard isLoaded else { return }
        try? await Task.sleep(for: delay)
        guard !Task.isCancelled else { return }
        store.save(draft, scope: scope)
    }

    public func saveNow(scope: ComposerDraftScope) {
        if isLoaded { store.save(draft, scope: scope) }
    }

    public func append(_ text: String) {
        draft = ComposerSubmission.appending(text, to: draft)
    }

    /// False when there is nothing to send. A sent draft is cleared, a failed one is kept.
    public func submit(
        scope: ComposerDraftScope,
        expand: (@MainActor (String) -> String?)?,
        willSend: @MainActor () -> Void,
        send: @escaping @MainActor (String) async -> ComposerSendResult
    ) -> Bool {
        guard canSend, let text = ComposerSubmission.outgoingText(draft, expand: expand) else { return false }
        error = nil
        isSubmitting = true
        willSend()

        Task { @MainActor in
            let result = await send(text)
            switch result {
            case .sent:
                draft = ""
                store.remove(scope: scope)
            case let .failed(message):
                error = message
            }
            isSubmitting = false
        }
        return true
    }
}
