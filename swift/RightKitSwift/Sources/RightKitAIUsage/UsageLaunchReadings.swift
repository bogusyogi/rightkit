#if os(macOS)
import Foundation
import RightKitSystem

extension UsageStore {
    /// What a host draws before any source has answered: the kept readings, then an empty one for each
    /// source never read, both without the disconnected, in the saved order. `disconnected` is asked
    /// about every known id.
    public static func launchReadings(
        archive: UsageArchive, sources: [any UsageSource], order: [String], nicknames: [String: String],
        disconnected: ([String]) -> Set<String>
    ) -> [UsageSnapshot] {
        let kept = archive.load()
        let unkept = sources.filter { kept[$0.id] == nil }
        let out = disconnected(Array(kept.keys) + unkept.map(\.id))
        let readings = UsageArchive.readings(kept, without: out, nicknames: nicknames)
        let waiting = unkept.filter { !out.contains($0.id) }.map { placeholder($0) }
        return RightKitSavedOrder.arrange(readings + waiting, by: order, id: \.id)
    }
}
#endif
