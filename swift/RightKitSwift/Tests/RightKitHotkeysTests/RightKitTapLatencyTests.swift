#if os(macOS)
import Testing
@testable import RightKitHotkeys

@Test func aWindowIsReportedOnceWhenItsSlowestCallPassedTheThreshold() {
    var latency = RightKitTapLatency(windowNanoseconds: 100, thresholdNanoseconds: 5_000)
    #expect(latency.note(spent: 9_000, now: 1_000) == nil)
    #expect(latency.note(spent: 1_000, now: 1_100) == RightKitTapSlowness(maxMicros: 9, averageMicros: 5, events: 2))
    #expect(latency.note(spent: 1_000, now: 1_200) == nil, "a new window starts empty")
}
#endif
