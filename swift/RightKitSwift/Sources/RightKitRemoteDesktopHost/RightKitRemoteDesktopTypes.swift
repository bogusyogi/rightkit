import Foundation

// The wire-neutral values of the remote desktop host and its rules. Foundation only, so an engine can
// mirror them over a C boundary.

public enum RightKitRemoteDesktopButton: UInt8, Sendable, CaseIterable {
    case left = 0
    case right = 1
    case middle = 2
}

/// One decoded input message. `x` and `y` are 0...1 from the top left of the shared display.
public enum RightKitRemoteDesktopInput: Sendable, Equatable {
    case pointerMove(x: Double, y: Double)
    case button(RightKitRemoteDesktopButton, down: Bool, x: Double, y: Double, clickCount: Int)
    /// Pixels, in CoreGraphics signs: positive `deltaY` scrolls up, positive `deltaX` scrolls left.
    case scroll(deltaX: Int32, deltaY: Int32)
    /// A macOS virtual key code.
    case key(code: UInt16, down: Bool)
    case releaseAll
}

public struct RightKitRemoteDesktopConfiguration: Sendable, Equatable {
    public var displayID: UInt32
    public var maximumHeight: Int
    public var framesPerSecond: Int
    public var bitsPerSecond: Int

    /// Out-of-range values are clamped: 720...1080 lines, 15...30 frames, 200 kbit/s...20 Mbit/s.
    public init(displayID: UInt32, maximumHeight: Int = 1080, framesPerSecond: Int = 30, bitsPerSecond: Int = 4_000_000) {
        self.displayID = displayID
        self.maximumHeight = min(max(maximumHeight, 720), 1080)
        self.framesPerSecond = min(max(framesPerSecond, 15), 30)
        self.bitsPerSecond = Self.clampedBitrate(bitsPerSecond)
    }

    static func clampedBitrate(_ value: Int) -> Int { min(max(value, 200_000), 20_000_000) }
}

/// One H.264 access unit in Annex B form. A keyframe starts with its SPS and PPS.
public struct RightKitRemoteDesktopFrame: Sendable, Equatable {
    public let data: Data
    public let isKeyframe: Bool
    public let timestampMicroseconds: UInt64
    public let width: Int
    public let height: Int
    public let geometryEpoch: UInt32
}

/// The encoded size of the shared display. Input must quote the `epoch` of the geometry it was aimed at.
public struct RightKitRemoteDesktopGeometry: Sendable, Equatable {
    public let epoch: UInt32
    public let width: Int
    public let height: Int
}

public enum RightKitRemoteDesktopStopReason: Sendable, Equatable {
    case requested
    case displayLost
    case screenRecordingRevoked
    case captureFailed(String)
    case encoderFailed(Int32)
}

public enum RightKitRemoteDesktopEvent: Sendable, Equatable {
    case frame(RightKitRemoteDesktopFrame)
    case geometry(RightKitRemoteDesktopGeometry)
    /// The screen is locked or the session left the console: no frames are sent and no input is taken.
    case locked(Bool)
    /// Some process holds secure keyboard entry (a password field).
    case secureInput(Bool)
    case stopped(RightKitRemoteDesktopStopReason)
}

public enum RightKitRemoteDesktopError: Error, Equatable {
    case screenRecordingNotGranted
    case consoleUnavailable
    case displayNotFound
    case encoderUnavailable(Int32)
    case stoppedWhileStarting
}

enum RightKitRemoteDesktopRules {
    /// Fits a pixel size into 16:9 at `maximumHeight` lines without upscaling, with even sides.
    static func encodedSize(pixelWidth: Double, pixelHeight: Double, maximumHeight: Int) -> (width: Int, height: Int) {
        guard pixelWidth > 0, pixelHeight > 0 else { return (2, 2) }
        let maximumWidth = Double(maximumHeight * 16 / 9)
        let scale = min(1, maximumWidth / pixelWidth, Double(maximumHeight) / pixelHeight)
        func even(_ value: Double) -> Int { max(2, Int(value.rounded()) & ~1) }
        return (even(pixelWidth * scale), even(pixelHeight * scale))
    }

    /// Maps 0...1 onto a display's global bounds, never past its last point. Nil for a non-finite input.
    static func point(x: Double, y: Double, originX: Double, originY: Double, width: Double, height: Double) -> (x: Double, y: Double)? {
        guard x.isFinite, y.isFinite, width >= 1, height >= 1 else { return nil }
        return (originX + min(max(x, 0) * width, width - 1), originY + min(max(y, 0) * height, height - 1))
    }

    /// Replaces each AVCC length prefix with a start code, after the parameter sets. Nil when malformed.
    static func annexB(avcc: [UInt8], lengthSize: Int, parameterSets: [[UInt8]]) -> Data? {
        guard (1...4).contains(lengthSize) else { return nil }
        let startCode: [UInt8] = [0, 0, 0, 1]
        var out = Data(capacity: avcc.count + 64)
        for set in parameterSets {
            out.append(contentsOf: startCode)
            out.append(contentsOf: set)
        }
        var offset = 0
        while offset < avcc.count {
            guard avcc.count - offset >= lengthSize else { return nil }
            let length = avcc[offset..<offset + lengthSize].reduce(0) { $0 << 8 | Int($1) }
            offset += lengthSize
            guard length > 0, length <= avcc.count - offset else { return nil }
            out.append(contentsOf: startCode)
            out.append(contentsOf: avcc[offset..<offset + length])
            offset += length
        }
        return out
    }
}

/// Whether the engine has been told that the console is locked. It is told for as long as a session runs,
/// also while capture is stopped: the engine stops capture on a lock, so capture cannot report the unlock.
struct RightKitRemoteDesktopLockWatch {
    private(set) var watching = false
    private var told = false

    /// A new session takes the screen to be unlocked; a second call during a session changes nothing.
    mutating func sessionBegan() {
        guard !watching else { return }
        watching = true
        told = false
    }

    mutating func sessionEnded() {
        watching = false
    }

    /// What to send the engine, or nil when there is nothing new or no session.
    mutating func observe(locked: Bool) -> Bool? {
        guard watching, locked != told else { return nil }
        told = locked
        return locked
    }
}

/// The keys and buttons the remote side holds down, so that each can be released exactly once.
struct RightKitRemoteDesktopHeld {
    static let modifierKeys: Set<UInt16> = [54, 55, 56, 58, 59, 60, 61, 62, 63]

    private(set) var keys: Set<UInt16> = []
    private(set) var buttons: Set<RightKitRemoteDesktopButton> = []

    /// Whether to post the event: a release of something not held is dropped.
    mutating func key(_ code: UInt16, down: Bool) -> Bool {
        if down {
            keys.insert(code)
            return true
        }
        return keys.remove(code) != nil
    }

    mutating func button(_ button: RightKitRemoteDesktopButton, down: Bool) -> Bool {
        if down { return buttons.insert(button).inserted }
        return buttons.remove(button) != nil
    }

    /// Everything to release, modifiers last, and forgets it.
    mutating func drain() -> (buttons: [RightKitRemoteDesktopButton], keys: [UInt16]) {
        let released = buttons.sorted { $0.rawValue < $1.rawValue }
        let plain = keys.subtracting(Self.modifierKeys).sorted()
        let modifiers = keys.intersection(Self.modifierKeys).sorted()
        buttons = []
        keys = []
        return (released, plain + modifiers)
    }
}
