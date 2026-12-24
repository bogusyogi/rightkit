import SwiftUI

/// The liquid form's five states. `needsYou` carries the count of questions waiting: that state is always
/// drawn with a count and words, never colour alone.
public enum LiquidState: Hashable, Sendable {
    case resting
    case working
    case needsYou(Int)
    case listening
    case done

    /// The state of the owner's work: what waits for them comes before work under way.
    public init(waiting: Int, busy: Bool) {
        self = waiting > 0 ? .needsYou(waiting) : busy ? .working : .resting
    }

    /// From a row id such as `<prefix>needs:2`. A word it does not know rests; an id without the prefix is nil.
    public init?(rowID: String, prefix: String) {
        guard rowID.hasPrefix(prefix) else { return nil }
        let token = rowID.dropFirst(prefix.count).split(separator: ":")
        switch token.first {
        case "needs": self = .needsYou(token.count > 1 ? Int(token[1]) ?? 0 : 0)
        case "working": self = .working
        case "listening": self = .listening
        case "done": self = .done
        default: self = .resting
        }
    }

    /// How many questions wait.
    public var waiting: Int {
        if case .needsYou(let count) = self { return count }
        return 0
    }

    var morphHalfPeriod: Double {
        switch self {
        case .resting, .done: 4
        case .working: 0.9
        case .needsYou: 2.5
        case .listening: 1.5
        }
    }

    var isNeedsYou: Bool {
        if case .needsYou = self { return true }
        return false
    }
}

struct LiquidShape: Shape {
    var phase: CGFloat

    var animatableData: CGFloat {
        get { phase }
        set { phase = newValue }
    }

    func path(in rect: CGRect) -> Path {
        let w = rect.width, h = rect.height, p = phase
        var path = Path()
        path.move(to: CGPoint(x: w * 0.5, y: h * (0.04 + 0.04 * p)))
        path.addCurve(to: CGPoint(x: w * (0.94 - 0.04 * p), y: h * 0.5),
                      control1: CGPoint(x: w * (0.76 + 0.08 * p), y: h * 0.01),
                      control2: CGPoint(x: w * 0.99, y: h * (0.25 + 0.08 * p)))
        path.addCurve(to: CGPoint(x: w * 0.5, y: h * (0.96 - 0.03 * p)),
                      control1: CGPoint(x: w * 0.94, y: h * (0.76 + 0.05 * p)),
                      control2: CGPoint(x: w * (0.75 - 0.08 * p), y: h * 0.99))
        path.addCurve(to: CGPoint(x: w * (0.06 + 0.04 * p), y: h * 0.5),
                      control1: CGPoint(x: w * (0.22 - 0.05 * p), y: h * 0.97),
                      control2: CGPoint(x: w * 0.01, y: h * (0.73 - 0.07 * p)))
        path.addCurve(to: CGPoint(x: w * 0.5, y: h * (0.04 + 0.04 * p)),
                      control1: CGPoint(x: w * 0.05, y: h * (0.24 - 0.04 * p)),
                      control2: CGPoint(x: w * (0.24 + 0.06 * p), y: h * 0.01))
        path.closeSubpath()
        return path
    }
}

/// The form alone, drawn in code. Under Reduce Motion it is steady: no morph, turn, nudge or settle, and the
/// listening ring stays at its first frame. The host puts a label beside it (see `LiquidFormView`).
public struct LiquidMark: View {
    private let state: LiquidState
    private let size: CGFloat
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var scheme

    public init(state: LiquidState, size: CGFloat = 40) {
        self.state = state
        self.size = size
    }

    public var body: some View {
        LiquidMotion(state: state, size: size, reduceMotion: reduceMotion, palette: .resolved(scheme))
            .id("\(state)-\(reduceMotion)")
    }
}

private struct LiquidMotion: View {
    let state: LiquidState
    let size: CGFloat
    let reduceMotion: Bool
    let palette: PorcelainPalette
    @State private var phase: CGFloat
    @State private var turn = false
    @State private var ring = false
    @State private var nudge = false

    init(state: LiquidState, size: CGFloat, reduceMotion: Bool, palette: PorcelainPalette) {
        self.state = state
        self.size = size
        self.reduceMotion = reduceMotion
        self.palette = palette
        _phase = State(initialValue: state == .done && !reduceMotion ? 1 : 0)
    }

    var body: some View {
        ZStack {
            if state == .listening {
                Circle().stroke(Color(porcelainHex: palette.liquid[1]), lineWidth: 2)
                    .scaleEffect(ring ? 1.54 : 1)
                    .opacity(ring ? 0 : 0.45)
            }
            LiquidShape(phase: phase)
                .fill(RadialGradient(stops: gradient, center: .init(x: 0.35, y: 0.3),
                                     startRadius: 0, endRadius: size * 0.875))
                .rotationEffect(.degrees(turn ? 360 : 0))
                .scaleEffect(scale)
        }
        .frame(width: size, height: size)
        .frame(height: size * 1.55)
        .accessibilityHidden(true)
        .onAppear(perform: animate)
    }

    private var gradient: [Gradient.Stop] {
        let colors = state.isNeedsYou ? palette.amber : palette.liquid
        return [Gradient.Stop(color: Color(porcelainHex: colors[0]), location: 0),
                Gradient.Stop(color: Color(porcelainHex: colors[1]), location: 0.55),
                Gradient.Stop(color: Color(porcelainHex: colors[2]), location: 1)]
    }

    private var scale: CGFloat {
        if state == .done { return 1 + phase * 0.08 }
        return nudge ? 1.08 : 1
    }

    private func animate() {
        guard !reduceMotion else { return }
        if state == .done {
            withAnimation(.easeOut(duration: 1)) { phase = 0 }
            return
        }
        withAnimation(.easeInOut(duration: state.morphHalfPeriod).repeatForever(autoreverses: true)) { phase = 1 }
        switch state {
        case .working:
            withAnimation(.linear(duration: 6).repeatForever(autoreverses: false)) { turn = true }
        case .listening:
            withAnimation(.easeOut(duration: 1.4).repeatForever(autoreverses: false)) { ring = true }
        case .needsYou:
            withAnimation(.easeInOut(duration: 0.8).repeatForever(autoreverses: true)) { nudge = true }
        case .resting, .done:
            break
        }
    }
}

/// The form with its label beneath, as one accessibility element carrying the label. The host supplies the
/// words (for `needsYou`, the count and the label, for example "Needs you · 1"), so colour is never the only
/// signal and a reduced-motion form is still named.
public struct LiquidFormView: View {
    private let state: LiquidState
    private let label: Text
    private let size: CGFloat

    public init(state: LiquidState, label: Text, size: CGFloat = 40) {
        self.state = state
        self.label = label
        self.size = size
    }

    public var body: some View {
        VStack(spacing: 10) {
            LiquidMark(state: state, size: size)
            label
                .font(.system(size: 12))
                .foregroundStyle(PorcelainColor.secondaryInk)
        }
        .accessibilityElement(children: .combine)
    }
}
