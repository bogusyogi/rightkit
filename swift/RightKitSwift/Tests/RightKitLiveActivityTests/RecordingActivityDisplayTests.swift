import Foundation
import Testing
@testable import RightKitLiveActivity

@Test func idleReadsAsReady() {
    #expect(RecordingActivityPhase.idle.displayed == .ready)
    #expect(RecordingActivityPhase.failed.displayed == .failed)
}

@Test func waveformBarsFitAndKeepAFloor() {
    #expect(StaticWaveformGeometry.barWidth(availableWidth: 62, barCount: 16, spacing: 2) == 2)
    #expect(StaticWaveformGeometry.barWidth(availableWidth: 0, barCount: 16, spacing: 2) == 1)
    #expect(StaticWaveformGeometry.barWidth(availableWidth: 10, barCount: 0, spacing: 2) == 0)
    #expect(StaticWaveformGeometry.barHeight(index: 0, barCount: 16, maxHeight: 0) == 3)
    let middle = StaticWaveformGeometry.barHeight(index: 7, barCount: 16, maxHeight: 100)
    #expect(middle > 3 && middle <= 72)
}
