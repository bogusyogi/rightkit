#if os(macOS)
import AppKit
import Foundation
import QuartzCore

// The process-wide front of one pill runtime for a host that calls in from any thread (a C ABI, for
// one): event decoding, bounded string reads, the open/shutdown gate and the main-thread hops. The
// exported symbols, their names and the wire numbers stay the host's; each symbol calls one method.

/// The host's numbers for the states `pushEvent` accepts.
public struct RightKitPillWireKinds: Sendable {
    public var hide, idle, recording, level, processing, statusDone, status, error: Int32

    public init(
        hide: Int32, idle: Int32, recording: Int32, level: Int32,
        processing: Int32, statusDone: Int32, status: Int32, error: Int32
    ) {
        self.hide = hide
        self.idle = idle
        self.recording = recording
        self.level = level
        self.processing = processing
        self.statusDone = statusDone
        self.status = status
        self.error = error
    }

    /// The numbers of `rightkit-dictation-pill`'s wire: hide 0, idle 1, recording 2, level 3,
    /// processing 4, done 5, status 6, error 7.
    public static let standard = RightKitPillWireKinds(
        hide: 0, idle: 1, recording: 2, level: 3, processing: 4, statusDone: 5, status: 6, error: 7
    )

    /// nil for a number that is none of the host's.
    public func event(kind: Int32, level value: Double, label: String?) -> RightKitPillEvent? {
        if kind == hide { return .hide }
        if kind == idle { return .idle }
        if kind == recording { return .recording }
        if kind == level { return .level(value) }
        if kind == processing { return .processing }
        if kind == statusDone { return .statusDone }
        if kind == status { return .status(label: label) }
        if kind == error { return .error(label: label) }
        return nil
    }
}

/// nil for a null pointer or a C string longer than `maxBytes`; never reads past `maxBytes + 1`.
public func rightKitBoundedCString(_ value: UnsafePointer<CChar>?, maxBytes: Int) -> String? {
    guard let value else { return nil }
    let length = strnlen(value, maxBytes + 1)
    guard length <= maxBytes else { return nil }
    return String(decoding: UnsafeRawBufferPointer(start: value, count: length), as: UTF8.self)
}

/// Open until `close()`. A token taken before a close stays stale after a later `open()`.
public final class RightKitPillLifecycle: @unchecked Sendable {
    private let lock = NSLock()
    private var live = true
    private var epoch: UInt64 = 0

    public init() {}

    public func token() -> UInt64? {
        lock.lock()
        defer { lock.unlock() }
        return live ? epoch : nil
    }

    public func isCurrent(_ token: UInt64) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return live && epoch == token
    }

    public func open() {
        lock.lock()
        defer { lock.unlock() }
        if !live {
            live = true
            epoch &+= 1
        }
    }

    public func close() {
        lock.lock()
        defer { lock.unlock() }
        if live {
            live = false
            epoch &+= 1
        }
    }
}

/// One per process. Every method may be called from any thread. Work queued before a `shutdown()`
/// is dropped; queries answer false while shut down. Queries block on the main thread.
public final class RightKitPillProcessHost: Sendable {
    private let kinds: RightKitPillWireKinds
    private let maxLabelBytes: Int
    private let maxClipboardJSONBytes: Int
    private let callbacks: RightKitPillCallbackQueue
    private let sounds: RightKitPillActionSounds
    private let makeRuntime: @MainActor @Sendable () -> RightKitPillRuntime
    private let lifecycle = RightKitPillLifecycle()
    @MainActor private var instance: RightKitPillRuntime?

    /// `makeRuntime` runs once, on the main thread, when the runtime is first needed.
    public init(
        kinds: RightKitPillWireKinds,
        maxLabelBytes: Int,
        maxClipboardJSONBytes: Int,
        callbacks: RightKitPillCallbackQueue,
        sounds: RightKitPillActionSounds,
        makeRuntime: @escaping @MainActor @Sendable () -> RightKitPillRuntime
    ) {
        self.kinds = kinds
        self.maxLabelBytes = maxLabelBytes
        self.maxClipboardJSONBytes = maxClipboardJSONBytes
        self.callbacks = callbacks
        self.sounds = sounds
        self.makeRuntime = makeRuntime
    }

    @MainActor private var runtime: RightKitPillRuntime {
        if let instance { return instance }
        let created = makeRuntime()
        instance = created
        return created
    }

    private func onMain(_ work: @escaping @MainActor @Sendable (RightKitPillRuntime) -> Void) {
        guard let token = lifecycle.token() else { return }
        RightKitPillMain.async {
            guard self.lifecycle.isCurrent(token) else { return }
            work(self.runtime)
        }
    }

    private func query(_ work: @MainActor @Sendable (RightKitPillRuntime) -> Bool) -> Bool {
        guard let token = lifecycle.token() else { return false }
        return RightKitPillMain.sync { () -> Bool in
            guard self.lifecycle.isCurrent(token) else { return false }
            return work(self.runtime)
        }
    }

    public func start() {
        lifecycle.open()
        callbacks.markCallbacksReady()
        onMain { $0.initialize() }
    }

    public func shutdown() {
        lifecycle.close()
        RightKitPillMain.async { self.runtime.shutdown() }
    }

    public func refreshActionSoundSettings() { sounds.refreshSettings() }

    public func pushEvent(kind: Int32, level: Double, cancellable: Bool, label: UnsafePointer<CChar>?) {
        let copiedLabel = rightKitBoundedCString(label, maxBytes: maxLabelBytes)
        let receivedAt = CACurrentMediaTime()
        guard let event = kinds.event(kind: kind, level: level, label: copiedLabel) else {
            callbacks.log("pill_bridge_rejected", "reason=unknown_kind")
            return
        }
        onMain { $0.pushEvent(event, cancellable: cancellable, receivedAt: receivedAt) }
    }

    public func reveal() { onMain { $0.reveal() } }

    public func setVisible(_ visible: Bool) { onMain { $0.setVisible(visible) } }

    public func isVisible() -> Bool { query { $0.isPanelVisible } }

    public func splashHandoffActive() -> Bool { query { $0.splashHandoffActive() } }

    /// Blocks until the main thread has run it.
    public func forceCompleteSplashHandoff(generation: UInt64) {
        guard let token = lifecycle.token() else { return }
        RightKitPillMain.sync {
            guard self.lifecycle.isCurrent(token) else { return }
            self.runtime.forceCompleteSplashHandoff(generation: generation)
        }
    }

    /// An unreadable or over-long list is applied as empty.
    public func setClipboardItems(json: UnsafePointer<CChar>?, mode: Int32, loaded: Bool, generation: UInt64) {
        let copiedJSON = rightKitBoundedCString(json, maxBytes: maxClipboardJSONBytes) ?? "[]"
        onMain { $0.setClipboard(json: copiedJSON, mode: mode, loaded: loaded, generation: generation) }
    }

    public func closeClipboard(generation: UInt64) { onMain { $0.closeClipboard(generation: generation) } }

    public func clipboardVisible() -> Bool { query { $0.clipboardVisible } }

    public func setHint(_ id: Int32) { onMain { $0.setHint(id) } }

    public func splashShow(generation: UInt64) -> Bool { query { $0.splashShow(generation: generation) } }

    public func splashDismiss(generation: UInt64) -> Bool { query { $0.splashDismiss(generation: generation) } }

    public func splashFlyIntoPill() { onMain { $0.flyIntoPill() } }

    /// `window` is null or a live `NSWindow`; it is retained before the main-thread hop.
    public func animateHubFromPill(_ window: UnsafeMutableRawPointer?) {
        guard let window else { return }
        let hubWindow = Unmanaged<NSWindow>.fromOpaque(window).takeUnretainedValue()
        onMain { $0.animateHubFromPill(hubWindow) }
    }

    /// `window` is null or a live `NSWindow`; it is retained before the main-thread hop.
    public func animateHubToPill(_ window: UnsafeMutableRawPointer?) {
        guard let window else { return }
        let hubWindow = Unmanaged<NSWindow>.fromOpaque(window).takeUnretainedValue()
        onMain { $0.animateHubToPill(hubWindow) }
    }
}
#endif
