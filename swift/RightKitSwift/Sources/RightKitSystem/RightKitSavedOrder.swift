/// A saved order of ids applied to a list that changes.
public enum RightKitSavedOrder {
    /// The items named in `order` first, in that order, then the others as they came.
    public static func arrange<T>(_ items: [T], by order: [String], id: (T) -> String) -> [T] {
        guard !order.isEmpty else { return items }

        var remaining = items
        var arranged: [T] = []
        for wanted in order {
            guard let index = remaining.firstIndex(where: { id($0) == wanted })
            else { continue }
            arranged.append(remaining.remove(at: index))
        }
        return arranged + remaining
    }

    /// The visible ids, then the remembered ones that are not visible now.
    public static func remember(_ visible: [String], keeping remembered: [String]) -> [String] {
        visible + remembered.filter { !visible.contains($0) }
    }
}
