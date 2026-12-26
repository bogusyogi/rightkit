#if os(iOS)
import Combine
import Foundation
import WatchConnectivity

public enum WatchPairingState: Equatable, Sendable {
    case unavailable
    case activating
    case paired(installed: Bool, reachable: Bool)
    case notPaired

    public var health: WatchPairingHealth {
        switch self {
        case let .paired(installed, reachable): installed && reachable ? .ready : .attention
        case .activating: .attention
        case .unavailable, .notPaired: .absent
        }
    }
}

/// How much the host should draw the user's eye to the Watch link.
public enum WatchPairingHealth: Equatable, Sendable {
    case ready, attention, absent
}

/// The phone's view of its watch, refreshed when the host's session notification fires.
public final class WatchPairingStore: NSObject, ObservableObject, @unchecked Sendable {
    @Published public private(set) var state: WatchPairingState = .activating
    @Published public private(set) var lastUpdated = Date()

    private let session: WCSession?
    private let activate: () -> Void
    private var sessionChangeObserver: AnyCancellable?

    /// Whether this device can pair with a Watch at all.
    public static var isSupported: Bool { WCSession.isSupported() }

    public init(sessionChanged: Notification.Name, activate: @escaping () -> Void) {
        session = WCSession.isSupported() ? WCSession.default : nil
        self.activate = activate
        super.init()
        guard session != nil else {
            state = .unavailable
            return
        }
        sessionChangeObserver = NotificationCenter.default.publisher(for: sessionChanged)
            .sink { [weak self] _ in self?.refresh() }
        state = .activating
        activate()
    }

    public func refresh() {
        guard let session else {
            publish(.unavailable)
            return
        }
        guard session.activationState == .activated else {
            publish(.activating)
            activate()
            return
        }
        publish(session.isPaired
            ? .paired(installed: session.isWatchAppInstalled, reachable: session.isReachable)
            : .notPaired)
    }

    private func publish(_ nextState: WatchPairingState) {
        DispatchQueue.main.async { [weak self] in
            self?.state = nextState
            self?.lastUpdated = Date()
        }
    }
}
#endif
