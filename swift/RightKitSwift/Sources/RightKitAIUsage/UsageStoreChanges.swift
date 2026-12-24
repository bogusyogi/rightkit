#if os(macOS)
import Combine

extension UsageStore {
    /// Fires when what a published state shows of the readings changes: a usage reading's status (at
    /// once for the present readings), a failed sign-in or the Claude account book.
    public var publishedChanges: AnyPublisher<Void, Never> {
        var changes = [
            $snapshots
                .map { snapshots in snapshots.filter { $0.kind == .usage }.map { "\($0.id)|\($0.status)" } }
                .removeDuplicates()
                .map { _ in () }
                .eraseToAnyPublisher(),
            $signInFailed.dropFirst().map { _ in () }.eraseToAnyPublisher(),
        ]
        if let book = claudeAccountBook {
            changes.append(book.$revision.dropFirst().map { _ in () }.eraseToAnyPublisher())
        }
        return Publishers.MergeMany(changes).eraseToAnyPublisher()
    }
}
#endif
