/// Value rules for an agent's face in an activity or widget. The host draws it and picks the colours.
public enum ActivityFace {
    public static func isDrowsy(_ state: String) -> Bool {
        ["sleeping", "drowsy", "sad"].contains(state.lowercased())
    }

    public static func isCheerful(_ state: String) -> Bool {
        ["happy", "excited", "celebrate", "playful"].contains(state.lowercased())
    }

    /// The channels, 0 to 1, of a six-digit hex colour with or without "#"; nil for anything else.
    public static func hexChannels(_ raw: String) -> (red: Double, green: Double, blue: Double)? {
        let hex = raw.hasPrefix("#") ? String(raw.dropFirst()) : raw
        guard hex.count == 6, let value = UInt32(hex, radix: 16) else { return nil }
        return (
            Double((value >> 16) & 0xFF) / 255,
            Double((value >> 8) & 0xFF) / 255,
            Double(value & 0xFF) / 255
        )
    }
}
