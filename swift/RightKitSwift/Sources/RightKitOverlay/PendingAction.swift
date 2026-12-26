import Foundation

/// One delayed action on the main queue. Scheduling again replaces the one that waits.
@MainActor
final class RightKitPendingAction {
    private var work: DispatchWorkItem?

    var isPending: Bool { work != nil }

    func schedule(after seconds: TimeInterval, _ action: @escaping @MainActor () -> Void) {
        work?.cancel()
        let next = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.work = nil
                action()
            }
        }
        work = next
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: next)
    }

    func cancel() {
        work?.cancel()
        work = nil
    }
}

/// Runs an action at once when `interval` has passed since the last time, else once after it.
@MainActor
public final class RightKitThrottledAction {
    private let interval: TimeInterval
    private let action: @MainActor () -> Void
    private let pending = RightKitPendingAction()
    private var last = Date.distantPast

    public init(interval: TimeInterval, action: @escaping @MainActor () -> Void) {
        self.interval = interval
        self.action = action
    }

    public func request() {
        guard Date().timeIntervalSince(last) < interval else {
            run()
            return
        }
        pending.schedule(after: interval) { [weak self] in self?.run() }
    }

    /// A change smaller than `step` is one of a stream and is throttled; a larger one runs now.
    public func changed(by delta: CGFloat, streamedBelow step: CGFloat) {
        if abs(delta) < step { request() } else { runNow() }
    }

    /// Runs now, in place of a run that waits.
    public func runNow() {
        pending.cancel()
        action()
    }

    private func run() {
        last = Date()
        action()
    }
}

/// Which target the pointer is on. A target is dropped only after `grace`, so that crossing a gap
/// keeps it.
@MainActor
public final class RightKitHoverGrace {
    private let grace: TimeInterval
    private let drop = RightKitPendingAction()

    public init(grace: TimeInterval) { self.grace = grace }

    public var isDropping: Bool { drop.isPending }

    /// `change` takes the new target, nil to drop the current one.
    public func move<Target: Equatable & Sendable>(from current: Target?, to target: Target?,
                                        change: @escaping @MainActor (Target?) -> Void) {
        if let target {
            drop.cancel()
            if target != current { change(target) }
        } else if current != nil, !drop.isPending {
            drop.schedule(after: grace) { change(nil) }
        }
    }

    public func cancel() { drop.cancel() }
}

/// Previews what a button does once the pointer has rested on it. After a press it waits until the
/// pointer has left.
@MainActor
public final class RightKitDwellPreview {
    private let dwell: TimeInterval
    private let pending = RightKitPendingAction()
    private var isArmed = true

    public init(dwell: TimeInterval) { self.dwell = dwell }

    public func hover(_ onButton: Bool, isPreviewing: Bool, preview: @escaping @MainActor (Bool) -> Void) {
        if onButton {
            guard !pending.isPending, !isPreviewing, isArmed else { return }
            pending.schedule(after: dwell) { preview(true) }
        } else {
            pending.cancel()
            isArmed = true
            if isPreviewing { preview(false) }
        }
    }

    public func press() {
        pending.cancel()
        isArmed = false
    }
}

/// A clock that ticks fast while something shows seconds and slowly otherwise.
@MainActor
public final class RightKitPacedClock {
    private let fast: TimeInterval
    private let slow: TimeInterval
    private let last: () -> Date
    private let tick: (Date) -> Void
    private var timer: Timer?

    /// Speeding up ticks at once. A slow tick comes only when `last` is old enough.
    public var isFast = false {
        didSet {
            guard isFast != oldValue, timer != nil else { return }
            schedule()
            if isFast { fire() }
        }
    }

    public init(fast: TimeInterval = 1, slow: TimeInterval = 30, last: @escaping () -> Date,
                tick: @escaping (Date) -> Void) {
        self.fast = fast
        self.slow = slow
        self.last = last
        self.tick = tick
    }

    public func start() { schedule() }

    public func stop() {
        timer?.invalidate()
        timer = nil
    }

    private func schedule() {
        timer?.invalidate()
        let timer = Timer(timeInterval: isFast ? fast : slow, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.fire() }
        }
        timer.tolerance = isFast ? fast / 10 : slow / 6
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    private func fire() {
        let now = Date()
        guard isFast || now.timeIntervalSince(last()) >= slow * 5 / 6 else { return }
        tick(now)
    }
}
