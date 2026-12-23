import Foundation

/// A line diff with "- ", "+ " and two-space prefixes.
public func makeSimpleDiff(oldText: String, newText: String) -> String {
    let oldLines = oldText.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
    let newLines = newText.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
    var removed = Set<Int>()
    var inserted = Set<Int>()
    for change in newLines.difference(from: oldLines) {
        switch change {
        case let .remove(offset, _, _):
            removed.insert(offset)
        case let .insert(offset, _, _):
            inserted.insert(offset)
        }
    }

    var output: [String] = []
    output.reserveCapacity(oldLines.count + newLines.count)

    var oldIndex = 0
    var newIndex = 0
    while oldIndex < oldLines.count || newIndex < newLines.count {
        if oldIndex < oldLines.count, removed.contains(oldIndex) {
            output.append("- \(oldLines[oldIndex])")
            oldIndex += 1
        } else if newIndex < newLines.count, inserted.contains(newIndex) {
            output.append("+ \(newLines[newIndex])")
            newIndex += 1
        } else if oldIndex < oldLines.count, newIndex < newLines.count {
            output.append("  \(newLines[newIndex])")
            oldIndex += 1
            newIndex += 1
        } else if oldIndex < oldLines.count {
            output.append("- \(oldLines[oldIndex])")
            oldIndex += 1
        } else {
            output.append("+ \(newLines[newIndex])")
            newIndex += 1
        }
    }

    return output.joined(separator: "\n")
}
