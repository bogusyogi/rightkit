import Foundation
import Observation

@MainActor
@Observable
public final class ExternalSchemeConsentStore {
    public struct Decision: Codable, Equatable, Sendable {
        public let scheme: String
        public let choice: Choice
        public let decidedAt: Date

        public init(scheme: String, choice: Choice, decidedAt: Date = Date()) {
            self.scheme = scheme
            self.choice = choice
            self.decidedAt = decidedAt
        }
    }

    public protocol Persisting: Sendable {
        func loadDecisions() -> [String: Decision]
        func saveDecisions(_ decisions: [String: Decision])
    }

    public private(set) var pendingRequest: PendingRequest?

    public private(set) var decisions: [String: Decision]

    public struct PendingRequest: Identifiable, Sendable {
        public let id = UUID()
        public let scheme: String
        public let url: URL
        public let origin: String?

        public init(scheme: String, url: URL, origin: String?) {
            self.scheme = scheme
            self.url = url
            self.origin = origin
        }
    }

    private let persistence: any Persisting
    private var continuations: [String: (Bool) -> Void] = [:]

    public let classifier: ExternalSchemeClassifier

    public init(persistence: any Persisting, classifier: ExternalSchemeClassifier) {
        self.persistence = persistence
        self.classifier = classifier
        self.decisions = persistence.loadDecisions()
    }

    public func remembered(for url: URL) -> Decision? {
        guard let key = classifier.consentKey(for: url) else { return nil }
        return decisions[key]
    }

    public func resolve(for url: URL, origin: String?) async -> Bool {
        guard classifier.requiresExternalConsent(url) else {
            return true
        }
        guard let key = classifier.consentKey(for: url) else { return false }
        if let remembered = decisions[key] {
            return remembered.choice == .allow
        }
        return await withCheckedContinuation { continuation in
            continuations[key] = { allowed in continuation.resume(returning: allowed) }
            pendingRequest = PendingRequest(scheme: key, url: url, origin: origin)
        }
    }

    public func recordDecision(choice: Decision.Choice, remember: Bool) {
        guard let request = pendingRequest else { return }
        pendingRequest = nil
        if remember {
            let decision = Decision(scheme: request.scheme, choice: choice)
            decisions[request.scheme] = decision
            persistence.saveDecisions(decisions)
        }
        continuations.removeValue(forKey: request.scheme)?(choice == .allow)
    }

    public func dismissPending() {
        guard let request = pendingRequest else { return }
        pendingRequest = nil
        continuations.removeValue(forKey: request.scheme)?(false)
    }

    public func forget(scheme: String) {
        let key = scheme.lowercased()
        guard decisions.removeValue(forKey: key) != nil else { return }
        persistence.saveDecisions(decisions)
    }
}

extension ExternalSchemeConsentStore {
    public struct UserDefaultsPersistence: Persisting {
        private let key: String
        nonisolated(unsafe) private let defaults: UserDefaults

        public init(key: String, defaults: UserDefaults = .standard) {
            self.key = key
            self.defaults = defaults
        }

        public func loadDecisions() -> [String: Decision] {
            guard let data = defaults.data(forKey: key) else { return [:] }
            return (try? JSONDecoder().decode([String: Decision].self, from: data)) ?? [:]
        }

        public func saveDecisions(_ decisions: [String: Decision]) {
            guard let data = try? JSONEncoder().encode(decisions) else { return }
            defaults.set(data, forKey: key)
        }
    }
}

extension ExternalSchemeConsentStore.Decision {
    public enum Choice: String, Codable, Sendable {
        case allow
        case deny
    }
}
