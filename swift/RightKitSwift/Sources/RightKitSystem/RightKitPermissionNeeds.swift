/// Which features that are on need which grant. The host names each feature in its own words.
public struct RightKitPermissionNeeds: Equatable, Sendable {
    public struct Features: Equatable, Sendable {
        public var sendPaste: Bool
        public var windowShortcuts: Bool
        public var fnCommand: Bool
        public var finderCutPaste: Bool
        public var dockClickMinimize: Bool
        public var autoQuit: Bool
        public var toolWheel: Bool
        public var launcher: Bool
        /// The launcher keeps its shortcut ahead of another app's.
        public var launcherHoldsShortcut: Bool
        public var snippetExpansion: Bool
        public var screenshotTools: Bool
        public var remoteScreen: Bool

        public init(sendPaste: Bool, windowShortcuts: Bool, fnCommand: Bool, finderCutPaste: Bool,
                    dockClickMinimize: Bool, autoQuit: Bool, toolWheel: Bool, launcher: Bool,
                    launcherHoldsShortcut: Bool, snippetExpansion: Bool, screenshotTools: Bool,
                    remoteScreen: Bool) {
            self.sendPaste = sendPaste
            self.windowShortcuts = windowShortcuts
            self.fnCommand = fnCommand
            self.finderCutPaste = finderCutPaste
            self.dockClickMinimize = dockClickMinimize
            self.autoQuit = autoQuit
            self.toolWheel = toolWheel
            self.launcher = launcher
            self.launcherHoldsShortcut = launcherHoldsShortcut
            self.snippetExpansion = snippetExpansion
            self.screenshotTools = screenshotTools
            self.remoteScreen = remoteScreen
        }
    }

    public enum Accessibility: Equatable, Sendable {
        case sendPaste, windowShortcuts, fnCommand, finderCutPaste, dockClickMinimize, autoQuit, toolWheel
        case launcherPaste, launcherShortcut, snippetExpansion
    }

    /// In the order they are listed to the person.
    public let accessibility: [Accessibility]
    public let screenRecording: Bool
    /// The background engine needs its own grants.
    public let engine: Bool

    /// Typed snippet keywords are replaced only while the launcher that holds them is on as well.
    public static func expandsSnippets(launcher: Bool, snippetExpansion: Bool) -> Bool {
        launcher && snippetExpansion
    }

    public init(_ on: Features) {
        let wanted: [(Bool, Accessibility)] = [
            (on.sendPaste, .sendPaste), (on.windowShortcuts, .windowShortcuts), (on.fnCommand, .fnCommand),
            (on.finderCutPaste, .finderCutPaste), (on.dockClickMinimize, .dockClickMinimize),
            (on.autoQuit, .autoQuit), (on.toolWheel, .toolWheel), (on.launcher, .launcherPaste),
            (on.launcher && on.launcherHoldsShortcut, .launcherShortcut),
            (Self.expandsSnippets(launcher: on.launcher, snippetExpansion: on.snippetExpansion), .snippetExpansion),
        ]
        accessibility = wanted.filter(\.0).map(\.1)
        screenRecording = on.screenshotTools
        engine = on.remoteScreen
    }
}

extension RightKitPermissionNeeds.Features {
    /// The features as a host's settings leave them on. Pasting what is sent needs `sharing` and its
    /// card (`sendShown`); screenshot tools need their card (`toolsShown`); the launcher holds its
    /// shortcut when the stored conflict answer is `takeOverAnswer`; observing or acting on the screen
    /// is a remote screen.
    public init(
        sharing: Bool, sendShown: Bool, windowShortcuts: Bool, fnCommand: Bool, finderCutPaste: Bool,
        dockClickMinimize: Bool, autoQuit: Bool, toolWheel: Bool, launcher: Bool,
        launcherConflictAnswer: String, takeOverAnswer: String, snippetExpansion: Bool,
        toolsShown: Bool, screenshotTools: Bool, remoteScreenObserve: Bool, remoteScreenAct: Bool
    ) {
        self.init(
            sendPaste: sharing && sendShown, windowShortcuts: windowShortcuts, fnCommand: fnCommand,
            finderCutPaste: finderCutPaste, dockClickMinimize: dockClickMinimize, autoQuit: autoQuit,
            toolWheel: toolWheel, launcher: launcher,
            launcherHoldsShortcut: launcherConflictAnswer == takeOverAnswer,
            snippetExpansion: snippetExpansion, screenshotTools: toolsShown && screenshotTools,
            remoteScreen: remoteScreenObserve || remoteScreenAct)
    }
}
