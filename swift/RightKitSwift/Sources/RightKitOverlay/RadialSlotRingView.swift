#if os(macOS)
import SwiftUI

public struct RightKitRadialSlot: Identifiable, Equatable, Sendable {
    public let id: String
    public let symbol: String
    public let marked: Bool

    public init(id: String, symbol: String, marked: Bool) {
        self.id = id
        self.symbol = symbol
        self.marked = marked
    }
}

/// The colours and hover animation of a slot ring. The host supplies every value.
public struct RightKitRadialSlotStyle: Sendable {
    public let fill: Color
    public let ink: Color
    public let markSymbol: String
    public let lift: Animation

    public init(fill: Color, ink: Color, markSymbol: String, lift: Animation) {
        self.fill = fill
        self.ink = ink
        self.markSymbol = markSymbol
        self.lift = lift
    }
}

public struct RightKitRadialSlotRingView: View {
    private let geometry: RightKitRadialGeometry
    private let layout: RightKitRadialSlotRing
    private let slotSize: CGFloat
    private let slots: [RightKitRadialSlot]
    private let bearing: Double
    private let hovered: Int?
    private let style: RightKitRadialSlotStyle

    public init(geometry: RightKitRadialGeometry, layout: RightKitRadialSlotRing, slotSize: CGFloat,
                slots: [RightKitRadialSlot], bearing: Double, hovered: Int?, style: RightKitRadialSlotStyle) {
        self.geometry = geometry
        self.layout = layout
        self.slotSize = slotSize
        self.slots = slots
        self.bearing = bearing
        self.hovered = hovered
        self.style = style
    }

    public var body: some View {
        ZStack {
            ForEach(Array(slots.enumerated()), id: \.element.id) { index, slot in
                let spot = layout.centre(index, of: slots.count, around: bearing, in: geometry)
                let lit = hovered == index
                ZStack {
                    Circle().fill(style.fill)
                    Circle().stroke(style.ink.opacity(lit ? 0.5 : 0.14), lineWidth: 1)
                    Image(systemName: slot.symbol)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(style.ink.opacity(lit ? 1 : 0.8))
                    if slot.marked {
                        Image(systemName: style.markSymbol)
                            .font(.system(size: 7, weight: .bold))
                            .foregroundStyle(style.ink)
                            .offset(x: 11, y: -11)
                    }
                }
                .frame(width: slotSize, height: slotSize)
                .scaleEffect(lit ? 1.12 : 1)
                .animation(style.lift, value: lit)
                .position(spot)
            }
        }
        .frame(width: geometry.size, height: geometry.size)
    }
}
#endif
