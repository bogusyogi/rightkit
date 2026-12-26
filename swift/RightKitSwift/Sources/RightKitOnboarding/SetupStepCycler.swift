/// Walks the highlight of a setup guide through its steps.
@MainActor
public enum SetupStepCycler {
    /// Calls `show` with the next step every `interval`, wrapping after `count`, until the task is
    /// cancelled. The caller shows step 0 itself; with reduced motion the highlight does not move.
    public static func run(
        count: Int, every interval: Duration, reducesMotion: Bool, show: (_ step: Int) -> Void
    ) async {
        guard !reducesMotion, count > 0 else { return }
        var step = 0
        while !Task.isCancelled {
            try? await Task.sleep(for: interval)
            guard !Task.isCancelled else { return }
            step = (step + 1) % count
            show(step)
        }
    }
}
