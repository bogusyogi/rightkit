#if os(macOS)
import AppKit
import Foundation
import RightKitLauncher

public struct ClipTab: Identifiable, Equatable {
    public var id: String
    public var title: String
    public var colour: String?
    public var selected: Bool
    public var editing: String?

    public init(id: String, title: String, colour: String?, selected: Bool, editing: String? = nil) {
        self.id = id
        self.title = title
        self.colour = colour
        self.selected = selected
        self.editing = editing
    }
}

public struct ClipCard: Identifiable {
    public var item: ClipItem
    public var stackCount = 1
    public var stackMembers: [String] = []
    public var thumb: NSImage?
    public var appColour: String
    public var boardDots: [String] = []
    public var iconPath: String?
    public var id: String { item.id }

    public init(item: ClipItem, appColour: String) {
        self.item = item
        self.appColour = appColour
    }
}

public struct ClipFilterPanel: Equatable {
    public var kinds: Set<ClipKind> = []
    public var apps: [ClipSourceApp] = []
    public var selectedApps: Set<String> = []
    public var date = "any"

    public init() {}
}

/// What a strip shows, decided by ``ClipStripSession``.
public struct ClipStripState {
    public var tabs: [ClipTab] = []
    public var query = ""
    public var chips: [String] = []
    public var searchOpen = false
    public var querySelected = false
    public var composition = ""
    public var filtersActive = false
    public var cards: [ClipCard] = []
    public var selected = 0
    public var total = 0
    public var focus = "cards"
    public var popover: RightKitStripPopover<ClipFilterPanel>?
    public var footer: String?
    public var footerAlert = false
    public var message: String?
    public var detail: String?
    public var stripAction: String?
}

/// The host's words. Each is asked for when it is shown.
public struct ClipStripWording {
    public var history: () -> String
    public var pinned: () -> String
    public var newBoard: () -> String
    public var lockedElsewhere: () -> String
    public var protectedOverCap: (Int) -> String
    public var itemCount: (Int) -> String
    public var newerHistory: () -> String
    public var unreadableHistory: () -> String
    public var showFolder: () -> String
    public var nothingPinned: () -> String
    public var nothingPinnedDetail: () -> String
    public var emptyBoard: (String) -> String
    public var emptyBoardDetail: () -> String
    public var noMatches: () -> String
    public var noMatchesDetail: () -> String
    public var empty: () -> String
    public var emptyDetail: () -> String
    public var unreadableItem: () -> String
    public var confirmDeleteStack: (Int) -> String
    public var deleted: () -> String
    public var confirmDeleteEmptyBoard: (String) -> String
    public var confirmDeleteBoard: (String, Int) -> String
    public var boardError: (ClipBoardError) -> String
    public var badColour: () -> String
    public var showingTab: (String) -> String
    /// The spoken line for a card at a one-based position among a total.
    public var spokenCard: (ClipCard, Int, Int) -> String

    public init(
        history: @escaping () -> String, pinned: @escaping () -> String, newBoard: @escaping () -> String,
        lockedElsewhere: @escaping () -> String, protectedOverCap: @escaping (Int) -> String,
        itemCount: @escaping (Int) -> String, newerHistory: @escaping () -> String,
        unreadableHistory: @escaping () -> String, showFolder: @escaping () -> String,
        nothingPinned: @escaping () -> String, nothingPinnedDetail: @escaping () -> String,
        emptyBoard: @escaping (String) -> String, emptyBoardDetail: @escaping () -> String,
        noMatches: @escaping () -> String, noMatchesDetail: @escaping () -> String,
        empty: @escaping () -> String, emptyDetail: @escaping () -> String,
        unreadableItem: @escaping () -> String, confirmDeleteStack: @escaping (Int) -> String,
        deleted: @escaping () -> String, confirmDeleteEmptyBoard: @escaping (String) -> String,
        confirmDeleteBoard: @escaping (String, Int) -> String,
        boardError: @escaping (ClipBoardError) -> String, badColour: @escaping () -> String,
        showingTab: @escaping (String) -> String, spokenCard: @escaping (ClipCard, Int, Int) -> String
    ) {
        self.history = history
        self.pinned = pinned
        self.newBoard = newBoard
        self.lockedElsewhere = lockedElsewhere
        self.protectedOverCap = protectedOverCap
        self.itemCount = itemCount
        self.newerHistory = newerHistory
        self.unreadableHistory = unreadableHistory
        self.showFolder = showFolder
        self.nothingPinned = nothingPinned
        self.nothingPinnedDetail = nothingPinnedDetail
        self.emptyBoard = emptyBoard
        self.emptyBoardDetail = emptyBoardDetail
        self.noMatches = noMatches
        self.noMatchesDetail = noMatchesDetail
        self.empty = empty
        self.emptyDetail = emptyDetail
        self.unreadableItem = unreadableItem
        self.confirmDeleteStack = confirmDeleteStack
        self.deleted = deleted
        self.confirmDeleteEmptyBoard = confirmDeleteEmptyBoard
        self.confirmDeleteBoard = confirmDeleteBoard
        self.boardError = boardError
        self.badColour = badColour
        self.showingTab = showingTab
        self.spokenCard = spokenCard
    }
}
#endif
