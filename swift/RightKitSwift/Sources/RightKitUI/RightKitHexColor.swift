import SwiftUI

extension Color {
    /// An sRGB colour from `0xRRGGBB`.
    public init(rightKitHex hex: UInt32, opacity: Double = 1) {
        self.init(
            .sRGB,
            red: Double((hex >> 16) & 0xff) / 255,
            green: Double((hex >> 8) & 0xff) / 255,
            blue: Double(hex & 0xff) / 255,
            opacity: opacity
        )
    }

    /// `0xRRGGBB` of the colour as it resolves in `scheme`, without its opacity.
    public func rightKitHex(in scheme: ColorScheme) -> UInt32 {
        var environment = EnvironmentValues()
        environment.colorScheme = scheme
        let resolved = resolve(in: environment)
        func channel(_ value: Float) -> UInt32 { UInt32((min(max(value, 0), 1) * 255).rounded()) }
        return (channel(resolved.red) << 16) | (channel(resolved.green) << 8) | channel(resolved.blue)
    }
}
