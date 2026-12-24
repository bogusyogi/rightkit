import SwiftUI

/// The time something stays on show.
public struct RightKitCountdownSpan: Equatable, Sendable {
    public var seconds: TimeInterval
    public var expiresAt: Date

    public init(seconds: TimeInterval, from start: Date = Date()) {
        self.seconds = seconds
        self.expiresAt = start.addingTimeInterval(seconds)
    }
}

/// Hands `content` the share of the span that is left, animated down to 0. It stops while `held` and then goes on
/// with the time left.
public struct RightKitCountdown<Content: View>: View {
    private let span: RightKitCountdownSpan
    private let held: Bool
    private let content: (CGFloat) -> Content

    @State private var fraction: CGFloat = 1
    @State private var left: TimeInterval = 0
    @State private var runStart: Date?

    public init(_ span: RightKitCountdownSpan, held: Bool, @ViewBuilder content: @escaping (CGFloat) -> Content) {
        self.span = span
        self.held = held
        self.content = content
    }

    public var body: some View {
        content(fraction)
            .onAppear { begin() }
            .onChange(of: span) { _, _ in begin() }
            .onChange(of: held) { _, nowHeld in
                if nowHeld { pause() } else { run() }
            }
    }

    private func begin() {
        left = max(0, span.expiresAt.timeIntervalSinceNow)
        set(CGFloat(left / max(span.seconds, 0.001)))
        if !held { run() }
    }

    private func run() {
        guard runStart == nil, left > 0 else { return }
        runStart = Date()
        withAnimation(.linear(duration: left)) { fraction = 0 }
    }

    private func pause() {
        guard let started = runStart else { return }
        left = max(0, left - Date().timeIntervalSince(started))
        runStart = nil
        set(CGFloat(left / max(span.seconds, 0.001)))
    }

    private func set(_ value: CGFloat) {
        runStart = nil
        var transaction = Transaction(animation: nil)
        transaction.disablesAnimations = true
        withTransaction(transaction) { fraction = min(max(value, 0), 1) }
    }
}
