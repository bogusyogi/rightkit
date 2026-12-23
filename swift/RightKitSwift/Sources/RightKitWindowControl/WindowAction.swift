/// A window placement command. Raw values are stable and safe to persist. Titles and default key
/// bindings are the host's.
public enum RightKitWindowAction: String, CaseIterable, Identifiable, Sendable {
    case leftHalf, rightHalf, topHalf, bottomHalf, centerHalf
    case topLeft, topRight, bottomLeft, bottomRight
    case firstThird, centerThird, lastThird
    case firstTwoThirds, centerTwoThirds, lastTwoThirds
    case firstFourth, secondFourth, thirdFourth, lastFourth
    case firstThreeFourths, lastThreeFourths
    case maximize, almostMaximize, maximizeHeight
    case larger, smaller, center, restore
    case nextDisplay, previousDisplay
    case nudgeLeft, nudgeRight, nudgeUp, nudgeDown

    public var id: String { rawValue }

    public var group: RightKitWindowActionGroup {
        switch self {
        case .leftHalf, .rightHalf, .topHalf, .bottomHalf, .centerHalf,
             .topLeft, .topRight, .bottomLeft, .bottomRight:
            return .halvesAndQuarters
        case .firstThird, .centerThird, .lastThird, .firstTwoThirds, .centerTwoThirds, .lastTwoThirds:
            return .thirds
        case .firstFourth, .secondFourth, .thirdFourth, .lastFourth, .firstThreeFourths, .lastThreeFourths:
            return .fourths
        case .maximize, .almostMaximize, .maximizeHeight:
            return .maximize
        case .larger, .smaller, .center, .restore:
            return .sizeAndPosition
        case .nextDisplay, .previousDisplay:
            return .displays
        case .nudgeLeft, .nudgeRight, .nudgeUp, .nudgeDown:
            return .nudge
        }
    }
}

public enum RightKitWindowActionGroup: String, CaseIterable, Sendable {
    case halvesAndQuarters, thirds, fourths, maximize, sizeAndPosition, displays, nudge
}
