import Foundation
import Testing
@testable import RightKitLiveActivity

@Test func idleReadsAsReady() {
    #expect(RecordingActivityPhase.idle.displayed == .ready)
    #expect(RecordingActivityPhase.failed.displayed == .failed)
}

@Test func waveformBarsFit() {
    #expect(StaticWaveformGeometry.barWidth(availableWidth: 62, barCount: 16, spacing: 2) == 2)
    #expect(StaticWaveformGeometry.barWidth(availableWidth: 0, barCount: 16, spacing: 2) == 1)
    #expect(StaticWaveformGeometry.barWidth(availableWidth: 10, barCount: 0, spacing: 2) == 0)
}
