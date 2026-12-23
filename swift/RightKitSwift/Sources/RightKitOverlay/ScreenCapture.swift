#if os(macOS)
import AppKit

/// The system screenshot tool, copying to the pasteboard.
public enum RightKitScreenCapture {
    public enum Mode: Sendable { case selection, screen, window }

    /// Starts a capture. `ended` gets the image when one reached the pasteboard.
    @MainActor
    public static func run(_ mode: Mode, ended: @escaping @MainActor @Sendable (NSImage?) -> Void) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        var arguments = ["-c", "-x"]
        switch mode {
        case .selection: arguments += ["-i", "-s"]
        case .window: arguments += ["-i", "-w"]
        case .screen: arguments += ["-D", String(displayNumberUnderMouse())]
        }
        let before = NSPasteboard.general.changeCount
        process.arguments = arguments
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        process.terminationHandler = { _ in
            Task { @MainActor in
                let board = NSPasteboard.general
                ended(board.changeCount != before ? NSImage(pasteboard: board) : nil)
            }
        }
        try process.run()
    }

    @MainActor
    private static func displayNumberUnderMouse() -> Int {
        let key = NSDeviceDescriptionKey("NSScreenNumber")
        let here = RightKitDisplayLookup.screen(at: NSEvent.mouseLocation, containment: .mouseInRect)
        guard let id = here?.deviceDescription[key] as? CGDirectDisplayID else { return 1 }
        var ids = [CGDirectDisplayID](repeating: 0, count: 16)
        var count: UInt32 = 0
        guard CGGetActiveDisplayList(16, &ids, &count) == .success,
              let index = ids.prefix(Int(count)).firstIndex(of: id) else { return 1 }
        return index + 1
    }
}
#endif
