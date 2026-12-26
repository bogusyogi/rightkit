/// Which of a host's tools may be offered and run, given its settings and what its launcher and
/// clipboard can do. The host names its tools and says what each one needs.
public struct RightKitToolGate: Equatable, Sendable {
    public enum Need: Equatable, Sendable {
        case nothing
        case screenshots
        case launcher
        case launcherNotes
        case clipboard
    }

    private let screenshotsOn: Bool
    private let launcherOn: Bool
    private let notesOn: Bool
    private let clipboardHistory: Bool
    private let clipboardStrip: Bool

    public init(screenshotsOn: Bool, launcherOn: Bool, notesOn: Bool, clipboardHistory: Bool, clipboardStrip: Bool) {
        self.screenshotsOn = screenshotsOn
        self.launcherOn = launcherOn
        self.notesOn = notesOn
        self.clipboardHistory = clipboardHistory
        self.clipboardStrip = clipboardStrip
    }

    /// Whether the tool appears at all.
    public func offers(_ need: Need) -> Bool {
        switch need {
        case .nothing: true
        case .screenshots: screenshotsOn
        case .launcher: launcherOn
        case .launcherNotes: launcherOn && notesOn
        case .clipboard: clipboardHistory
        }
    }

    /// Whether an offered tool can run now. The clipboard opens in its strip, else in the launcher.
    public func enables(_ need: Need) -> Bool {
        need != .clipboard || clipboardStrip || launcherOn
    }

    /// Whether the clipboard tool opens the strip rather than the launcher.
    public var opensClipboardStrip: Bool { clipboardStrip }
}
