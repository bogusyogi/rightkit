import Foundation
import Observation

/// Draws decoded pictures for a session.
@MainActor
public protocol RemoteDesktopVideoSink: AnyObject {
    /// Returns false when the access unit could not be decoded and a keyframe is needed.
    func show(_ accessUnit: Data) -> Bool
    func clear()
}

public enum RemoteDesktopPicture: Equatable, Sendable {
    case waiting, live, stale
}

public enum RemoteDesktopPointerMode: Sendable {
    case trackpad, direct
}

/// The viewer's rules: view-only first, control only on request and only over a live picture,
/// and everything held is released whenever either is lost.
@MainActor @Observable
public final class RemoteDesktopSession {
    public static let staleAfter: TimeInterval = 2
    /// The longest a lost or ignored keyframe request is waited on before asking again.
    public static let keyframeRetry: TimeInterval = 1

    public private(set) var path: RemoteDesktopPath = .connecting
    public private(set) var picture: RemoteDesktopPicture = .waiting
    public private(set) var controlling = false
    public private(set) var controlRequested = false
    public private(set) var stopReason: String?
    public private(set) var latched: Set<RemoteDesktopModifier> = []
    public var mode: RemoteDesktopPointerMode = .trackpad

    @ObservationIgnored public weak var sink: (any RemoteDesktopVideoSink)?
    @ObservationIgnored private let transport: any RemoteDesktopTransport
    @ObservationIgnored private let now: () -> Date
    @ObservationIgnored private var held = RemoteDesktopHeld()
    @ObservationIgnored private var lastSignal = Date.distantPast
    @ObservationIgnored private var geometry: UInt32?
    /// The decoder was cleared or refused a picture, so what is on screen is older than the computer's.
    @ObservationIgnored private var needsKeyframe = false
    @ObservationIgnored private var keyframeAsked = Date.distantPast

    public init(transport: any RemoteDesktopTransport, now: @escaping () -> Date = { Date() }) {
        self.transport = transport
        self.now = now
    }

    public var canSendInput: Bool { controlling && picture == .live && path.carriesPicture }

    public func run() async {
        guard path != .stopped else { return }
        for await event in transport.start() { apply(event) }
        stop()
    }

    public func apply(_ event: RemoteDesktopEvent) {
        guard path != .stopped else { return }
        switch event {
        case let .path(next):
            if next == .stopped { return stop() }
            path = next
            if !next.carriesPicture { dropPicture() }
        case let .frame(frame):
            guard path.carriesPicture else { return }
            if let geometry, geometry != frame.geometry {
                dropControl()
                sink?.clear()
                picture = .waiting
                self.geometry = nil
                // A new layout's keyframe may already have been used under the old number.
                needsKeyframe = true
            }
            guard sink?.show(frame.data) == true else {
                needsKeyframe = true
                askForKeyframe()
                return
            }
            needsKeyframe = false
            keyframeAsked = .distantPast
            if geometry != frame.geometry {
                geometry = frame.geometry
                transport.confirmGeometry(frame.geometry)
            }
            lastSignal = now()
            picture = .live
        case .unchanged:
            guard path.carriesPicture, picture != .waiting, !needsKeyframe else { return }
            lastSignal = now()
            picture = .live
        case let .control(granted):
            if granted, controlRequested, picture == .live {
                controlling = true
            } else {
                dropControl()
            }
        case let .stopped(reason):
            stopReason = reason
            stop()
        }
    }

    /// Call a few times a second to notice a picture that stopped being current.
    public func checkFreshness() {
        if needsKeyframe, path.carriesPicture { askForKeyframe() }
        guard picture == .live, now().timeIntervalSince(lastSignal) > Self.staleAfter else { return }
        dropControl()
        picture = .stale
        transport.requestKeyframe()
    }

    public func requestControl() {
        guard picture == .live, path.carriesPicture, !controlling else { return }
        controlRequested = true
        transport.requestControl()
    }

    public func endControl() {
        dropControl()
    }

    public func send(_ input: RemoteDesktopInput) {
        guard canSendInput else { return }
        held.track(input)
        transport.send(input)
    }

    public func click(_ button: RemoteDesktopButton, x: Double, y: Double) {
        send(.button(button, down: true, x: x, y: y))
        send(.button(button, down: false, x: x, y: y))
    }

    public func toggle(_ modifier: RemoteDesktopModifier) {
        guard canSendInput else { return }
        let down = !latched.contains(modifier)
        if down { latched.insert(modifier) } else { latched.remove(modifier) }
        send(.key(modifier.rawValue, down: down))
    }

    public func tap(_ key: RemoteDesktopSpecialKey) {
        tap(usage: key.rawValue)
    }

    /// Soft keyboard text, sent as US-layout keystrokes so latched modifiers make shortcuts.
    /// Characters that layout cannot produce are dropped.
    public func type(_ text: String) {
        for character in text {
            guard let stroke = RemoteDesktopKeystroke(character) else { continue }
            let shift = RemoteDesktopModifier.shift
            let addShift = stroke.shift && !latched.contains(shift)
            if addShift { send(.key(shift.rawValue, down: true)) }
            tap(usage: stroke.usage)
            if addShift { send(.key(shift.rawValue, down: false)) }
        }
    }

    private func tap(usage: UInt16) {
        send(.key(usage, down: true))
        send(.key(usage, down: false))
    }

    /// Lets go of every held key and button.
    public func releaseAll() {
        for up in held.releaseAll() { transport.send(up) }
        latched = []
    }

    public func stop() {
        guard path != .stopped else { return }
        dropPicture()
        path = .stopped
        transport.stop()
    }

    private func askForKeyframe() {
        guard now().timeIntervalSince(keyframeAsked) >= Self.keyframeRetry else { return }
        keyframeAsked = now()
        transport.requestKeyframe()
    }

    private func dropControl() {
        releaseAll()
        if controlling || controlRequested {
            controlling = false
            controlRequested = false
            transport.releaseControl()
        }
    }

    private func dropPicture() {
        dropControl()
        picture = .waiting
        if geometry != nil {
            // A still screen sends no new picture on its own once the path is back.
            needsKeyframe = true
            keyframeAsked = .distantPast
        }
        geometry = nil
        sink?.clear()
    }
}
