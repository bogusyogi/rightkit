import SwiftUI

/// One row of a settings card with the text a search reads. A foot line belongs to the row above it.
public struct SettingsRowSpec: Identifiable {
    public let id: String
    public let isFoot: Bool
    public let text: String
    public let isPinned: Bool
    public let isAlert: Bool
    public let view: AnyView

    public init<Content: View>(
        id: String, isFoot: Bool = false, text: String = "", isPinned: Bool = false, isAlert: Bool = false,
        view: Content
    ) {
        self.id = id
        self.isFoot = isFoot
        self.text = text
        self.isPinned = isPinned
        self.isAlert = isAlert
        self.view = AnyView(view)
    }
}

public struct SettingsRowList {
    public private(set) var rows: [SettingsRowSpec] = []

    public init() {}

    public mutating func add(_ spec: SettingsRowSpec?) {
        if let spec { rows.append(spec) }
    }

    public mutating func add(_ specs: [SettingsRowSpec]) {
        rows.append(contentsOf: specs)
    }

    public mutating func add<Content: View>(id: String, text: String = "", pinned: Bool = false, _ view: Content) {
        rows.append(SettingsRowSpec(id: id, text: text, isPinned: pinned, view: view))
    }

    public mutating func foot<Content: View>(id: String, alert: Bool = false, _ view: Content) {
        rows.append(SettingsRowSpec(id: id, isFoot: true, isAlert: alert, view: view))
    }
}

public struct SettingsCardSpec: Identifiable {
    public let id: String
    public let title: String
    public let rows: [SettingsRowSpec]

    public init(id: String, title: String, rows: [SettingsRowSpec]) {
        self.id = id
        self.title = title
        self.rows = rows
    }
}

public struct SettingsCardList {
    public private(set) var cards: [SettingsCardSpec] = []

    public init() {}

    public mutating func add(_ title: String, _ rows: [SettingsRowSpec]) {
        if rows.isEmpty { return }
        cards.append(SettingsCardSpec(id: "\(cards.count).\(title)", title: title, rows: rows))
    }
}
