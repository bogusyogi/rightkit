#if os(iOS)
import Foundation

/// A share extension's whole job: take the first accepted item once, queue it, and complete the
/// request, or cancel it with the host's wording.
@MainActor
public final class ShareIntakeRunner {
    private let configuration: ShareIntakeConfiguration
    private let errorDomain: String
    private let rejectedMessage: String
    private let queueFailedMessage: String
    private var started = false

    public init(
        configuration: ShareIntakeConfiguration,
        errorDomain: String,
        rejectedMessage: String,
        queueFailedMessage: String
    ) {
        self.configuration = configuration
        self.errorDomain = errorDomain
        self.rejectedMessage = rejectedMessage
        self.queueFailedMessage = queueFailedMessage
    }

    /// Later calls do nothing.
    public func runOnce(in context: NSExtensionContext?, accepted: ShareAcceptedTypes = .documentsAndMedia) {
        guard !started else { return }
        started = true
        Task { @MainActor in
            let extractor = ShareItemExtractor(configuration: configuration, accepted: accepted)
            let payload = await extractor.extractFirst(from: (context?.inputItems as? [NSExtensionItem]) ?? [])
            guard let payload else {
                context?.cancelRequest(withError: rejection())
                return
            }
            do {
                try SharedImportQueue(configuration: configuration).enqueue(payload)
                context?.completeRequest(returningItems: [], completionHandler: nil)
            } catch {
                context?.cancelRequest(withError: queueFailure(error))
            }
        }
    }

    func rejection() -> NSError {
        NSError(domain: errorDomain, code: 2, userInfo: [NSLocalizedDescriptionKey: rejectedMessage])
    }

    func queueFailure(_ underlying: Error) -> NSError {
        NSError(domain: errorDomain, code: 1, userInfo: [
            NSLocalizedDescriptionKey: queueFailedMessage,
            NSUnderlyingErrorKey: underlying,
        ])
    }
}
#endif
