#if os(iOS)
import Combine
import Foundation
import StoreKit
import UIKit

/// Asks for an App Store review after enough successful uses, at most once per interval.
@MainActor
public final class ReviewPromptController: ObservableObject {
    private let successKey: String
    private let lastPromptKey: String
    private let defaults: UserDefaults
    private let now: () -> Date
    private let minimumSuccesses: Int
    private let minimumPromptInterval: TimeInterval

    public init(
        successKey: String,
        lastPromptKey: String,
        minimumSuccesses: Int = 5,
        minimumPromptInterval: TimeInterval = 90 * 24 * 60 * 60,
        defaults: UserDefaults = .standard,
        now: @escaping () -> Date = Date.init
    ) {
        self.successKey = successKey
        self.lastPromptKey = lastPromptKey
        self.minimumSuccesses = minimumSuccesses
        self.minimumPromptInterval = minimumPromptInterval
        self.defaults = defaults
        self.now = now
    }

    public var successCount: Int { defaults.integer(forKey: successKey) }

    @discardableResult
    public func recordSuccess() -> Bool {
        defaults.set(successCount + 1, forKey: successKey)
        return shouldRequestReview
    }

    public var shouldRequestReview: Bool {
        guard successCount >= minimumSuccesses else { return false }
        guard let last = defaults.object(forKey: lastPromptKey) as? Date else { return true }
        return now().timeIntervalSince(last) >= minimumPromptInterval
    }

    public func requestIfAppropriate() {
        guard shouldRequestReview else { return }
        guard let scene = UIApplication.shared.connectedScenes
            .compactMap({ $0 as? UIWindowScene })
            .first(where: { $0.activationState == .foregroundActive }) else { return }
        defaults.set(now(), forKey: lastPromptKey)
        SKStoreReviewController.requestReview(in: scene)
    }
}
#endif
