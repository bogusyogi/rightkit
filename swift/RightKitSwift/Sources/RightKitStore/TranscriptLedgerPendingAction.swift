public extension TranscriptLedger {
    /// Takes the slot's action under the cross-process lock, so two processes cannot both run it.
    /// Nil when there is none, it is too old, or the lock is unavailable.
    func takeExclusively(_ slot: PendingActionSlot) -> String? {
        withExclusiveTranscriptLock { slot.take() } ?? nil
    }
}
