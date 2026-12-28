#if os(macOS)
import Combine

extension UsageStore {
    /// Fires when what a published state shows of the readings changes: anything in a usage reading,
    /// its figures, read time, reset, error and account included (at once for the present readings),
    /// a failed sign-in or the Claude account book. The same reading again is not reported.
    public var publishedChanges: AnyPublisher<Void, Never> {
        var changes = [
            $snapshots
                .map { snapshots in snapshots.filter { $0.kind == .usage } }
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
