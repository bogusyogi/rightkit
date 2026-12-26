import SwiftUI
#if os(macOS)
import AppKit
#endif
#if !os(watchOS)
import UniformTypeIdentifiers
#endif

/// Red, green, blue and alpha, each 0 to 1, from `#RRGGBB` or `#RRGGBBAA`.
public enum RightKitHexColor {
    public static func components(_ text: String) -> (red: Double, green: Double, blue: Double, alpha: Double)? {
        let digits = text.replacingOccurrences(of: "#", with: "")
        guard digits.count == 6 || digits.count == 8, let value = UInt64(digits, radix: 16) else { return nil }
        let hasAlpha = digits.count == 8
        let rgb = hasAlpha ? value >> 8 : value
        let alpha = hasAlpha ? Double(value & 0xFF) / 255 : 1
        return (Double((rgb >> 16) & 0xFF) / 255, Double((rgb >> 8) & 0xFF) / 255, Double(rgb & 0xFF) / 255, alpha)
    }
}

/// The two-tone squares that show through a see-through colour.
public struct RightKitCheckerboard: View {
    private let size: CGFloat
    private let dark: Color
    private let light: Color

    public init(size: CGFloat, dark: Color, light: Color) {
        self.size = size
        self.dark = dark
        self.light = light
    }

    public var body: some View {
        Canvas { context, area in
            let columns = Int(area.width / size) + 1
            let rows = Int(area.height / size) + 1
            for row in 0..<rows {
                for column in 0..<columns {
                    context.fill(Path(CGRect(x: CGFloat(column) * size, y: CGFloat(row) * size,
                                             width: size, height: size)),
                                 with: .color((row + column) % 2 == 0 ? dark : light))
                }
            }
        }
    }
}

#if !os(watchOS)
public struct RightKitMenuItem: Identifiable {
    public var id = UUID()
    public var title: String
    public var key: Character?
    public var modifiers: EventModifiers
    /// The shortcut in menu glyphs, for hosts that draw their own menu.
    public var shortcut: String
    public var checked: Bool
    public var children: [RightKitMenuItem]?
    public var isDivider: Bool
    public var action: () -> Void

    public init(title: String = "", key: Character? = nil, modifiers: EventModifiers = [], shortcut: String = "",
                checked: Bool = false, children: [RightKitMenuItem]? = nil, isDivider: Bool = false,
                action: @escaping () -> Void = {}) {
        self.title = title
        self.key = key
        self.modifiers = modifiers
        self.shortcut = shortcut
        self.checked = checked
        self.children = children
        self.isDivider = isDivider
        self.action = action
    }

    public static var divider: RightKitMenuItem { RightKitMenuItem(isDivider: true) }
}

/// The items of a context menu, with submenus, ticks and key equivalents.
public struct RightKitMenuItems: View {
    private let items: [RightKitMenuItem]

    public init(items: [RightKitMenuItem]) {
        self.items = items
    }

    public var body: some View {
        ForEach(items) { item in
            if item.isDivider {
                Divider()
            } else if let children = item.children {
                Menu(item.title) { RightKitMenuItems(items: children) }
            } else if let key = item.key {
                Button { item.action() } label: { label(item) }
                    .keyboardShortcut(KeyEquivalent(key), modifiers: item.modifiers)
            } else {
                Button { item.action() } label: { label(item) }
            }
        }
    }

    @ViewBuilder private func label(_ item: RightKitMenuItem) -> some View {
        if item.checked {
            Label(item.title, systemImage: "checkmark")
        } else {
            Text(verbatim: item.title)
        }
    }
}

/// Reading what was dropped. Each answers on the main queue.
public enum RightKitDroppedText {
    /// The UTF-8 text stored under `type`.
    public static func data(_ provider: NSItemProvider, type: String,
                            then use: @escaping @Sendable (String) -> Void) {
        provider.loadDataRepresentation(forTypeIdentifier: type) { data, _ in
            guard let data, let text = String(data: data, encoding: .utf8) else { return }
            DispatchQueue.main.async { use(text) }
        }
    }

    /// A dropped string that starts with `prefix`, without it.
    public static func string(_ provider: NSItemProvider, prefix: String,
                              then use: @escaping @Sendable (String) -> Void) {
        _ = provider.loadObject(ofClass: NSString.self) { object, _ in
            guard let text = object as? String, text.hasPrefix(prefix) else { return }
            let rest = String(text.dropFirst(prefix.count))
            DispatchQueue.main.async { use(rest) }
        }
    }
}

/// A tab that takes dropped items and, when it can move, is dragged and takes other dragged tabs.
public struct RightKitTabDragDrop: ViewModifier {
    private let id: String
    private let movable: Bool
    private let itemType: UTType
    private let tabPrefix: String
    private let onItem: @Sendable (String) -> Void
    private let onTab: @Sendable (String) -> Void

    /// An item drag carries its id under `itemType`; a tab drag carries `tabPrefix` and the tab's id.
    public init(id: String, movable: Bool, itemType: UTType, tabPrefix: String,
                onItem: @escaping @Sendable (String) -> Void, onTab: @escaping @Sendable (String) -> Void) {
        self.id = id
        self.movable = movable
        self.itemType = itemType
        self.tabPrefix = tabPrefix
        self.onItem = onItem
        self.onTab = onTab
    }

    @ViewBuilder public func body(content: Content) -> some View {
        if movable {
            content
                .onDrag { dragProvider() }
                .onDrop(of: dropTypes, isTargeted: nil) { providers in drop(providers) }
        } else {
            content
                .onDrop(of: dropTypes, isTargeted: nil) { providers in drop(providers) }
        }
    }

    var dropTypes: [UTType] { movable ? [itemType, .plainText] : [itemType] }

    func dragProvider() -> NSItemProvider { NSItemProvider(object: (tabPrefix + id) as NSString) }

    func drop(_ providers: [NSItemProvider]) -> Bool {
        guard let provider = providers.first else { return false }
        if provider.hasItemConformingToTypeIdentifier(itemType.identifier) {
            RightKitDroppedText.data(provider, type: itemType.identifier, then: onItem)
            return true
        }
        RightKitDroppedText.string(provider, prefix: tabPrefix, then: onTab)
        return true
    }
}

#endif

/// Calls `start` once when a drag over the view passes `distance`.
public struct RightKitDragStart: ViewModifier {
    private let distance: CGFloat
    private let start: () -> Void
    @State private var dragging = false

    public init(distance: CGFloat, start: @escaping () -> Void) {
        self.distance = distance
        self.start = start
    }

    public func body(content: Content) -> some View {
        content.gesture(DragGesture(minimumDistance: distance).onChanged { _ in
            guard !dragging else { return }
            dragging = true
            start()
        }.onEnded { _ in dragging = false })
    }
}

#if os(macOS)
/// An installed app's icon by bundle id, or a rounded swatch when there is none.
public struct RightKitBundleIcon: View {
    private let bundleID: String?
    private let side: CGFloat
    private let fallback: Color
    @MainActor private static var cache: [String: NSImage] = [:]

    public init(bundleID: String?, side: CGFloat, fallback: Color) {
        self.bundleID = bundleID
        self.side = side
        self.fallback = fallback
    }

    public var body: some View {
        if let bundleID, let icon = Self.icon(for: bundleID) {
            Image(nsImage: icon).resizable().interpolation(.high).frame(width: side, height: side)
        } else {
            RoundedRectangle(cornerRadius: side * 0.24)
                .fill(fallback)
                .frame(width: side, height: side)
        }
    }

    @MainActor private static func icon(for bundleID: String) -> NSImage? {
        if let hit = cache[bundleID] { return hit }
        guard let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID) else { return nil }
        let icon = NSWorkspace.shared.icon(forFile: url.path)
        cache[bundleID] = icon
        return icon
    }
}
#endif
