import SwiftUI

/// A view's identity, value and attributes, published through accessibility.
public struct RightKitAccessibilityPublication: Sendable {
    public let id: String
    public var label: String
    public var value: String?
    public var attrs: [(String, String)]

    public init(_ id: String, label: String = "", value: String? = nil, attrs: [(String, String)] = []) {
        self.id = id
        self.label = label
        self.value = value
        self.attrs = attrs
    }

    /// One `key=value` line per attribute.
    public var hint: String {
        attrs
            .map { "\($0.0)=\($0.1.replacingOccurrences(of: "\r", with: " ").replacingOccurrences(of: "\n", with: " "))" }
            .joined(separator: "\n")
    }

    /// `label` as an id: lowercase, with `_` for everything but letters and numbers.
    public static func slug(_ label: String) -> String {
        label.map { $0.isLetter || $0.isNumber ? $0.lowercased() : "_" }.joined()
    }
}

/// Makes the native element of a publication, drawn behind its view.
public typealias RightKitAccessibilityPublisher = @MainActor (RightKitAccessibilityPublication) -> AnyView

private struct AccessibilityPublisherKey: EnvironmentKey {
    static var defaultValue: RightKitAccessibilityPublisher? { nil }
}

extension EnvironmentValues {
    public var accessibilityPublisher: RightKitAccessibilityPublisher? {
        get { self[AccessibilityPublisherKey.self] }
        set { self[AccessibilityPublisherKey.self] = newValue }
    }
}

private struct AccessibilityPublicationMark: ViewModifier {
    let item: RightKitAccessibilityPublication
    @Environment(\.accessibilityPublisher) private var publisher

    @ViewBuilder
    func body(content: Content) -> some View {
        if let publisher {
            labeled(content)
                .background { publisher(item).allowsHitTesting(false) }
        } else {
            labeled(content)
        }
    }

    @ViewBuilder
    private func labeled(_ content: Content) -> some View {
        let tagged = content.accessibilityIdentifier(item.id)
        switch (item.label.isEmpty, item.value) {
        case (true, nil): tagged
        case (false, nil): tagged.accessibilityLabel(item.label)
        case (true, let value?): tagged.accessibilityValue(value)
        case (false, let value?): tagged.accessibilityLabel(item.label).accessibilityValue(value)
        }
    }
}

extension View {
    @ViewBuilder
    public func publishAccessibility(_ item: RightKitAccessibilityPublication, children: AccessibilityChildBehavior? = nil) -> some View {
        if let children {
            self.accessibilityElement(children: children).modifier(AccessibilityPublicationMark(item: item))
        } else {
            self.modifier(AccessibilityPublicationMark(item: item))
        }
    }

    @ViewBuilder
    public func publishAccessibility(ifPresent item: RightKitAccessibilityPublication?, children: AccessibilityChildBehavior? = nil) -> some View {
        if let item {
            self.publishAccessibility(item, children: children)
        } else {
            self
        }
    }

    /// Sets the identifier and the attributes only.
    public func accessibilityTag(_ id: String, attrs: [(String, String)] = []) -> some View {
        self.accessibilityIdentifier(id)
            .accessibilityHint(RightKitAccessibilityPublication(id, attrs: attrs).hint)
    }
}
