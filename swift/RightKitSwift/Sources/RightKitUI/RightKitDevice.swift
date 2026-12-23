#if canImport(UIKit) && !os(watchOS)
import UIKit
#endif

/// The device idiom. Where there is no UIKit, it answers as a phone.
@MainActor
public enum RightKitDevice {
    public static var isPad: Bool {
        #if canImport(UIKit) && !os(watchOS)
        UIDevice.current.userInterfaceIdiom == .pad
        #else
        false
        #endif
    }

    public static var isPhone: Bool {
        #if canImport(UIKit) && !os(watchOS)
        UIDevice.current.userInterfaceIdiom == .phone
        #else
        true
        #endif
    }
}
