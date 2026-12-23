import Foundation
#if os(iOS)
import UIKit
#endif

/// The user's haptic opt-out (on until turned off) and a per-event repeat throttle.
@MainActor
public struct RightKitHapticGate<Event: Hashable> {
    private let enabledKey: String
    private let minimumInterval: TimeInterval
    private var lastPlayed: [Event: Date] = [:]

    public init(enabledKey: String, minimumInterval: TimeInterval) {
        self.enabledKey = enabledKey
        self.minimumInterval = minimumInterval
    }

    public var isEnabled: Bool {
        (UserDefaults.standard.object(forKey: enabledKey) as? Bool) ?? true
    }

    /// Whether `event` should play now; an admitted event starts its interval.
    public mutating func admit(_ event: Event, now: Date = Date()) -> Bool {
        guard isEnabled else { return false }
        if let last = lastPlayed[event], now.timeIntervalSince(last) < minimumInterval { return false }
        lastPlayed[event] = now
        return true
    }
}

/// The moments a recording app marks with haptics.
public enum RightKitHapticCue: CaseIterable, Sendable {
    case tap, recordStarted, recordStopped, completed, cancelled
}

/// One call on a feedback generator. `impact(nil)` is the style's default strength.
public enum RightKitHapticStep: Equatable, Sendable {
    case impact(Double?), prepareImpact, success, warning, prepareNotification
}

/// Impact strengths 0...1 for the start and stop cues.
public struct RightKitHapticIntensities: Sendable {
    public var recordStarted, recordStopped: Double

    public init(recordStarted: Double, recordStopped: Double) {
        self.recordStarted = recordStarted
        self.recordStopped = recordStopped
    }

    public func steps(for cue: RightKitHapticCue) -> [RightKitHapticStep] {
        switch cue {
        case .tap: [.impact(nil), .prepareImpact]
        case .recordStarted: [.impact(recordStarted), .prepareImpact]
        case .recordStopped: [.impact(recordStopped), .prepareImpact, .success]
        case .completed: [.success, .prepareNotification]
        case .cancelled: [.warning, .prepareNotification]
        }
    }
}

#if os(iOS)
@MainActor
public final class RightKitHaptics {
    private let intensities: RightKitHapticIntensities
    private let impact: UIImpactFeedbackGenerator
    private let notification = UINotificationFeedbackGenerator()

    public init(style: UIImpactFeedbackGenerator.FeedbackStyle, intensities: RightKitHapticIntensities) {
        self.impact = UIImpactFeedbackGenerator(style: style)
        self.intensities = intensities
    }

    public func prepare() {
        impact.prepare()
        notification.prepare()
    }

    public func play(_ cue: RightKitHapticCue) {
        for step in intensities.steps(for: cue) {
            switch step {
            case .impact(let intensity?): impact.impactOccurred(intensity: CGFloat(intensity))
            case .impact(nil): impact.impactOccurred()
            case .prepareImpact: impact.prepare()
            case .success: notification.notificationOccurred(.success)
            case .warning: notification.notificationOccurred(.warning)
            case .prepareNotification: notification.prepare()
            }
        }
    }
}
#endif
