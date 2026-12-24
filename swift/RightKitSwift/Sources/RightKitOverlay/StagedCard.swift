#if os(macOS)
import SwiftUI

/// Whether a card is on stage, so that one that is gone is still drawn while it leaves and a late
/// entrance or exit of an older one does nothing.
@MainActor
public final class RightKitStagedCard<Slot>: ObservableObject {
    @Published public private(set) var isPresent = false
    private let entrance: TimeInterval
    private var generation = 0
    private var last: Slot?

    /// `entrance` is how long a new card stands before it comes out.
    public init(entrance: TimeInterval = 0.02) { self.entrance = entrance }

    /// What to draw for `slot`.
    public func drawn(_ slot: Slot?) -> Slot? {
        if let slot {
            last = slot
            return slot
        }
        return isPresent ? last : nil
    }

    /// `place` sets a new card where it starts, `retarget` moves one that is up, `enter` brings it
    /// out and `leave` takes it away, calling its argument when it has left.
    public func sync(_ slot: Slot?, place: (Slot) -> Void, retarget: (Slot) -> Void,
                     enter: @escaping @MainActor () -> Void,
                     leave: (_ left: @escaping @MainActor () -> Void) -> Void) {
        guard let slot else {
            if isPresent { close(leave) }
            return
        }
        last = slot
        generation += 1
        let run = generation
        if isPresent {
            retarget(slot)
            enter()
            return
        }
        isPresent = true
        place(slot)
        DispatchQueue.main.asyncAfter(deadline: .now() + entrance) { [weak self] in
            MainActor.assumeIsolated {
                guard let self, run == self.generation else { return }
                enter()
            }
        }
    }

    private func close(_ leave: (_ left: @escaping @MainActor () -> Void) -> Void) {
        generation += 1
        let run = generation
        leave { [weak self] in
            guard let self, run == self.generation else { return }
            self.isPresent = false
        }
    }
}
#endif
