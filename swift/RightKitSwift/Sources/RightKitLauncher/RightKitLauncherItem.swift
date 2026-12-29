#if os(macOS)
import AppKit

/// The headings a launcher session puts its own rows under. The host's enum adds its own and orders them.
public protocol RightKitLauncherSections: RawRepresentable, Equatable, Sendable where RawValue == Int {
    static var answer: Self { get }
    static var open: Self { get }
    static var pinned: Self { get }
    static var apps: Self { get }
    static var running: Self { get }
    static var quicklinks: Self { get }
    static var snippets: Self { get }
    static var commands: Self { get }
    static var shortcuts: Self { get }
    static var clipboard: Self { get }
    static var dictionary: Self { get }
    static var files: Self { get }
    static var notes: Self { get }
    static var assistant: Self { get }
    static var web: Self { get }
    /// Rows found by meaning.
    static var related: Self { get }
}

extension RightKitLauncherSections {
    public static var related: Self { .notes }
}

/// What one row says and the symbol it shows.
public struct RightKitLauncherText: Equatable, Sendable {
    public var title: String
    public var subtitle: String?
    public var symbol: String

    public init(_ title: String, _ subtitle: String?, _ symbol: String) {
        self.title = title
        self.subtitle = subtitle
        self.symbol = symbol
    }
}

public struct RightKitLauncherItem<Kind: RightKitLauncherSections>: RightKitLauncherRow {
    public struct Note: Equatable {
        public let id: String
        public let text: String
        public let pinned: Bool
        public let trashed: Bool
    }

    public let id: String
    public let section: Kind
    public let title: String
    public let subtitle: String?
    public let symbol: String
    public var iconPath: String?
    public var image: NSImage?
    public var app: NSRunningApplication?
    /// The app path pinning this row stores.
    public var pinPath: String?
    /// The launcher stays up when the row runs.
    public var keepsOpen: Bool
    public var note: Note?
    public var clipID: String?
    public var chatID: String?
    public var isAction = false
    public var runPlain: (@MainActor () -> Void)?
    public var run: @MainActor () -> Void

    public init(id: String, section: Kind, _ text: RightKitLauncherText, iconPath: String? = nil,
                image: NSImage? = nil, keepsOpen: Bool = false, clipID: String? = nil,
                run: @escaping @MainActor () -> Void) {
        self.id = id
        self.section = section
        title = text.title
        subtitle = text.subtitle
        symbol = text.symbol
        self.iconPath = iconPath
        self.image = image
        self.keepsOpen = keepsOpen
        self.clipID = clipID
        self.run = run
    }

    public var notePinned: Bool { note?.pinned == true }

    public func drawsSame(as other: Self) -> Bool {
        id == other.id && section == other.section && title == other.title && subtitle == other.subtitle
            && iconPath == other.iconPath && symbol == other.symbol && keepsOpen == other.keepsOpen
            && app?.processIdentifier == other.app?.processIdentifier && pinPath == other.pinPath
    }
}

public enum RightKitLauncherAsk: Sendable {
    case off
    /// The launcher asks and shows the answer.
    case here
    /// The question goes to ChatGPT.
    case handoff
}

public struct RightKitLauncherOptions: Equatable, Sendable {
    public var currency: Bool
    public var dictionary: Bool
    public var shortcuts: Bool
    public var calculator: Bool
    public var ask: RightKitLauncherAsk
    /// Nil turns the web search row off.
    public var webEngine: RightKitWebEngine?

    public init(currency: Bool, dictionary: Bool, shortcuts: Bool, calculator: Bool, ask: RightKitLauncherAsk,
                webEngine: RightKitWebEngine?) {
        self.currency = currency
        self.dictionary = dictionary
        self.shortcuts = shortcuts
        self.calculator = calculator
        self.ask = ask
        self.webEngine = webEngine
    }

    /// From a host's stored settings. `offValue` and `handoffValue` are what its ask setting holds for those
    /// two; any other value asks here. With web search off there is no engine.
    public init(currency: Bool, dictionary: Bool, shortcuts: Bool, calculator: Bool,
                storedAsk: String, offValue: String, handoffValue: String,
                webSearch: Bool, webEngine: RightKitWebEngine) {
        let ask: RightKitLauncherAsk = storedAsk == offValue ? .off : storedAsk == handoffValue ? .handoff : .here
        self.init(currency: currency, dictionary: dictionary, shortcuts: shortcuts, calculator: calculator,
                  ask: ask, webEngine: webSearch ? webEngine : nil)
    }
}

public enum RightKitLauncherAppPlace: Sendable {
    case pinned, recent, running, match
}

/// The host's words: what a row says, and what a person types to reach one.
public protocol RightKitLauncherWords {
    var clipboardPrefixes: [String] { get }
    var notesPrefixes: [String] { get }
    var askPrefixes: [String] { get }
    /// Typed after a notes prefix, lists the deleted notes.
    var trashWord: String { get }
    /// With its trailing space.
    var definePrefix: String { get }
    var quitAllPhrase: String { get }
    var questionOpeners: Set<String> { get }
    /// What the notes command and the ask command are found by, and what choosing one types.
    var notesCommand: (names: [String], types: String) { get }
    var askCommand: (names: [String], types: String) { get }
    var commandRunning: String { get }
    var shell: RightKitShellCommand.Words { get }

    func appSubtitle(_ place: RightKitLauncherAppPlace, pinned: Bool, running: Bool) -> String?
    var appSymbol: String { get }
    var quitAll: RightKitLauncherText { get }
    var conversionSymbol: String { get }
    func answer(_ answer: String, to question: String) -> RightKitLauncherText
    func openURL(_ typed: String) -> RightKitLauncherText
    func openPath(_ name: String, path: String, isDirectory: Bool) -> RightKitLauncherText
    func quicklink(_ name: String, argument: String, target: String) -> RightKitLauncherText
    func snippet(_ name: String, firstLine: String) -> RightKitLauncherText
    func note(_ note: RightKitNote, trashed: Bool) -> RightKitLauncherText
    func newNote(_ text: String) -> RightKitLauncherText
    var noDeletedNotes: RightKitLauncherText { get }
    var deletedNotes: RightKitLauncherText { get }
    func askHint(_ ask: RightKitLauncherAsk) -> RightKitLauncherText
    func askHere(_ question: String) -> RightKitLauncherText
    func handoff(_ question: String, hasApp: Bool) -> RightKitLauncherText
    func chat(_ entry: RightKitLauncherChatEntry) -> RightKitLauncherText
    func webSearch(_ text: String, engine: RightKitWebEngine) -> RightKitLauncherText
    func command(_ name: String) -> RightKitLauncherText
    var notesCommandRow: RightKitLauncherText { get }
    func askCommandRow(_ ask: RightKitLauncherAsk) -> RightKitLauncherText
    func shortcut(_ name: String, alias: String?) -> RightKitLauncherText
    /// `found` is nil while the lookup runs and empty when there is no entry.
    func definition(_ word: String, found: String?) -> RightKitLauncherText
    func file(_ name: String, folder: String, isDirectory: Bool) -> RightKitLauncherText
    func searchCut(_ cut: RightKitFileSearch.Cut) -> RightKitLauncherText
}

extension RightKitLauncherItem {
    /// The same row under another heading.
    public func moved(to section: Kind) -> Self {
        var row = Self(id: "\(section):\(id)", section: section,
                       RightKitLauncherText(title, subtitle, symbol), iconPath: iconPath,
                       image: image, keepsOpen: keepsOpen, clipID: clipID, run: run)
        row.note = note
        return row
    }
}

extension RightKitLauncherRelatedTexts {
    /// The titles that go with a query. Only sections known to hold names: a clipboard row's title is what was
    /// copied, private or not, and what a host's own section holds is not known here.
    static func names<Kind: RightKitLauncherSections>(of rows: [RightKitLauncherItem<Kind>]) -> [String] {
        let named: [Kind] = [
            .open, .pinned, .apps, .running, .quicklinks, .snippets, .commands, .shortcuts, .files, .notes,
        ]
        return rows.filter { $0.clipID == nil && named.contains($0.section) }.map(\.title)
    }
}

/// A clipboard entry that may be found by meaning, and the row that shows it.
public struct RightKitLauncherRelatedClip<Row> {
    public let key: String
    public let body: String
    public let isPrivate: Bool
    public let row: Row

    public init(key: String, body: String, isPrivate: Bool, row: Row) {
        self.key = key
        self.body = body
        self.isPrivate = isPrivate
        self.row = row
    }
}
#endif
