#if os(macOS)
import CoreGraphics
import Foundation
import RightKitAccessibility

/// Keeps the handlers of several features on one event tap in step with what the host wants. The tap
/// runs only while a feature is wanted.
@MainActor
public final class RightKitTapFeatures {
    public struct Feature {
        let name: String
        let priority: Int
        let isWanted: () -> Bool
        let handler: RightKitTapHandler
        let reset: () -> Void

        public init(_ name: String, priority: Int, isWanted: @escaping () -> Bool,
                    handler: @escaping RightKitTapHandler, reset: @escaping () -> Void) {
            self.name = name
            self.priority = priority
            self.isWanted = isWanted
            self.handler = handler
            self.reset = reset
        }
    }

    private let hub: RightKitWatchedEventTap
    private let features: [Feature]
    private var tokens: [String: RightKitEventTapToken] = [:]

    public init(hub: RightKitWatchedEventTap, features: [Feature]) {
        self.hub = hub
        self.features = features
    }

    public var isRunning: Bool { hub.isRunning }
    public var isWanted: Bool { features.contains { $0.isWanted() } }

    /// False when the tap is wanted and macOS refuses it.
    public func sync() -> Bool {
        guard isWanted else {
            stop()
            return true
        }
        guard hub.start() else { return false }
        for feature in features {
            if feature.isWanted() {
                guard tokens[feature.name] == nil else { continue }
                tokens[feature.name] = hub.register(priority: feature.priority, handler: feature.handler)
            } else if let token = tokens.removeValue(forKey: feature.name) {
                hub.unregister(token)
                feature.reset()
            }
        }
        return true
    }

    public func stop() {
        for token in tokens.values { hub.unregister(token) }
        tokens.removeAll()
        for feature in features { feature.reset() }
        hub.stop()
    }
}

extension RightKitFnCommandTap.Status {
    /// The state and detail a host publishes to other processes.
    public var published: (state: String, detail: String) {
        switch self {
        case .refused: ("failed", "could not create the HID event tap")
        case .notRunning: ("failed", "the key tap is not running")
        default: (rawValue, "")
        }
    }
}

/// Runs a ``RightKitFnCommandRemap`` on a tap of its own. It needs Input Monitoring as well as
/// Accessibility.
@MainActor
public final class RightKitFnCommandTap {
    public enum Status: String, Sendable {
        case off, needsAccessibility, needsInputMonitoring, refused, notRunning, running
    }

    private let remap: RightKitFnCommandRemap
    private let hub: RightKitWatchedEventTap
    private var token: RightKitEventTapToken?
    private var refused = false

    /// `hub` is a HID tap for key and flags-changed events.
    public init(remap: RightKitFnCommandRemap, hub: RightKitWatchedEventTap) {
        self.remap = remap
        self.hub = hub
    }

    public func status(isWanted: Bool) -> Status {
        guard isWanted else { return .off }
        guard RightKitAXTrust.isTrusted() else { return .needsAccessibility }
        guard CGPreflightListenEventAccess() else { return .needsInputMonitoring }
        if refused { return .refused }
        return hub.isRunning ? .running : .notRunning
    }

    /// False when it is wanted and a permission or the tap itself is refused.
    public func sync(isWanted: Bool) -> Bool {
        guard isWanted, CGPreflightListenEventAccess() else {
            stop()
            return !isWanted
        }
        refused = !hub.start()
        guard !refused else { return false }
        if token == nil {
            token = hub.register(priority: 0, handler: { [remap] in remap.handle($0, $1) })
        }
        remap.startWatching()
        return true
    }

    public func stop() {
        remap.stopWatching()
        if let token { hub.unregister(token) }
        token = nil
        hub.stop()
        remap.reset()
        refused = false
    }
}

/// Keeps features that need Accessibility in step with settings and the grant. While the grant or a
/// tap is missing it tries again when that may have changed.
@MainActor
public final class RightKitAccessibleFeatures {
    public enum Outcome: Sendable {
        case settled
        /// Try again later.
        case retry
        /// Try again later, and leave the features after this one as they are until then.
        case halt
    }

    public struct Feature {
        let isWanted: () -> Bool
        let sync: (_ wanted: Bool) -> Outcome
        let stop: () -> Void

        public init(isWanted: @escaping () -> Bool, sync: @escaping (_ wanted: Bool) -> Outcome,
                    stop: @escaping () -> Void) {
            self.isWanted = isWanted
            self.sync = sync
            self.stop = stop
        }
    }

    private let features: [Feature]
    private let state: () -> String
    private let onChange: () -> Void
    private var published = ""
    private lazy var recheck = RightKitAXTrustRecheck { [weak self] in self?.reconcile() }

    /// `onChange` runs after a pass that left `state` or the grant different.
    public init(_ features: [Feature], state: @escaping () -> String, onChange: @escaping () -> Void) {
        self.features = features
        self.state = state
        self.onChange = onChange
    }

    public var isWanted: Bool { features.contains { $0.isWanted() } }

    public func reconcile() {
        syncFeatures()
        let signature = "\(RightKitAXTrust.isTrusted())|\(state())"
        guard signature != published else { return }
        published = signature
        onChange()
    }

    public func stop() {
        recheck.set(false)
        for feature in features { feature.stop() }
    }

    private func syncFeatures() {
        guard isWanted else {
            stop()
            return
        }
        guard RightKitAXTrust.isTrusted() else {
            for feature in features { feature.stop() }
            recheck.set(true)
            return
        }
        var retry = false
        defer { recheck.set(retry) }
        for feature in features {
            let outcome = feature.sync(feature.isWanted())
            if outcome != .settled { retry = true }
            if outcome == .halt { return }
        }
    }
}
#endif
