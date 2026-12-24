import Foundation

#if os(macOS)
/// The alerts of a usage and session watching app.
public enum RightKitAlertKind: Equatable, Sendable {
    case sessionEnd
    case usageReset
    case usageResetNotice
    case sessionLimit
    case weeklyLimit
    case threshold
    case driveCapacity
    case driveHealth
    case pasteBlocked
    /// Previews the person asked for; they are shown whatever the settings say.
    case testNotice
    case usageResetPreview
    case limitPreview
}

/// What the person chose about alerts.
public struct RightKitAlertChoices: Equatable, Sendable {
    public var notifications: Bool
    public var watchesSessions: Bool
    public var announcesSessionEnd: Bool
    public var sessionEndSound: Bool
    public var announcesUsageReset: Bool
    public var usageResetSound: Bool
    public var announcesSessionLimit: Bool
    public var announcesWeeklyLimit: Bool
    public var limitSound: Bool
    public var announcesDriveAlerts: Bool
    public var driveSound: Bool

    public init(notifications: Bool, watchesSessions: Bool, announcesSessionEnd: Bool, sessionEndSound: Bool,
                announcesUsageReset: Bool, usageResetSound: Bool, announcesSessionLimit: Bool,
                announcesWeeklyLimit: Bool, limitSound: Bool, announcesDriveAlerts: Bool, driveSound: Bool) {
        self.notifications = notifications
        self.watchesSessions = watchesSessions
        self.announcesSessionEnd = announcesSessionEnd
        self.sessionEndSound = sessionEndSound
        self.announcesUsageReset = announcesUsageReset
        self.usageResetSound = usageResetSound
        self.announcesSessionLimit = announcesSessionLimit
        self.announcesWeeklyLimit = announcesWeeklyLimit
        self.limitSound = limitSound
        self.announcesDriveAlerts = announcesDriveAlerts
        self.driveSound = driveSound
    }
}

/// How one alert is given: whether its sound plays, whether it is shown or only heard, and for how long.
public struct RightKitAlertPlan: Equatable, Sendable {
    public let sound: Bool
    public let announced: Bool
    public let seconds: TimeInterval

    /// Shows the alert, and plays its sound only when it has one and the surface took it.
    @MainActor
    public func present(show: () -> Bool, play: () -> Void) {
        if show(), sound { play() }
    }

    /// Nil when the person turned this kind of alert off.
    public static func plan(_ kind: RightKitAlertKind, _ choices: RightKitAlertChoices) -> RightKitAlertPlan? {
        let long: TimeInterval = 6
        let short: TimeInterval = 5
        func given(_ allowed: Bool = true, sound: Bool, announced: Bool = true,
                   seconds: TimeInterval) -> RightKitAlertPlan? {
            allowed ? RightKitAlertPlan(sound: sound, announced: announced, seconds: seconds) : nil
        }
        let on = choices.notifications
        switch kind {
        case .sessionEnd:
            return given(on && choices.watchesSessions, sound: choices.sessionEndSound,
                         announced: choices.announcesSessionEnd, seconds: long)
        case .usageReset:
            return given(on, sound: choices.usageResetSound, announced: choices.announcesUsageReset, seconds: short)
        case .usageResetNotice:
            return given(on && choices.announcesUsageReset, sound: choices.limitSound, seconds: long)
        case .sessionLimit:
            return given(on && choices.announcesSessionLimit, sound: choices.limitSound, seconds: long)
        case .weeklyLimit:
            return given(on && choices.announcesWeeklyLimit, sound: choices.limitSound, seconds: long)
        case .threshold:
            return given(on, sound: false, seconds: long)
        case .driveCapacity, .driveHealth:
            return given(on && choices.announcesDriveAlerts, sound: choices.driveSound, seconds: long)
        case .pasteBlocked:
            return given(on, sound: false, seconds: long)
        case .testNotice:
            return given(sound: choices.sessionEndSound, seconds: short)
        case .usageResetPreview:
            return given(sound: choices.usageResetSound, seconds: short)
        case .limitPreview:
            return given(sound: choices.limitSound, seconds: long)
        }
    }
}
#endif
