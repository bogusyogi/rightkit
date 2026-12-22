import XCTest
@testable import RightKitAudio

@MainActor
private final class FakePlayer: OwnedMediaPlayer {
    var mediaState: OwnedMediaState = .playing
    var otherAudioPlaying = true
    var resumed = 0
    func pauseMedia() { mediaState = .paused }
    func resumeMedia() { mediaState = .playing; resumed += 1 }
}

final class CaptureRulesTests: XCTestCase {
    private let messages = CaptureRecoveryRules.Messages(
        sessionContended: "c", inputDidNotStart: "i", backgroundStartRefused: "b", other: "o"
    )

    func testRetryAndReasonFollowTheCode() {
        let contended = NSError(domain: "t", code: CaptureRecoveryRules.sessionActivationContendedCode)
        XCTAssertTrue(CaptureRecoveryRules.isRetryable(contended))
        XCTAssertEqual(CaptureRecoveryRules.failureReason(contended, messages: messages), "c")
        let other = NSError(domain: "t", code: 1)
        XCTAssertFalse(CaptureRecoveryRules.isRetryable(other))
        XCTAssertEqual(CaptureRecoveryRules.failureReason(other, messages: messages), "o")
    }

    @MainActor
    func testResumesOnlyWhatItPaused() {
        let player = FakePlayer()
        let owner = OwnedMediaPause(playerName: "p", player: { player }, record: { _, _ in })
        owner.resumeIfOwned(reason: "none")
        XCTAssertEqual(player.resumed, 0)
        owner.pauseIfPlaying(sessionID: "s", source: "t")
        owner.resumeIfOwned(reason: "done")
        owner.resumeIfOwned(reason: "again")
        XCTAssertEqual(player.resumed, 1)
    }

    func testSilentBarsSettleAndStopRedrawing() {
        var bars = [Double](repeating: 0, count: 25)
        for _ in 0..<200 {
            guard let next = LevelBarSmoother.step(bars, level: 0, now: 0, reduceResourceUsage: false) else { break }
            bars = next
        }
        XCTAssertNil(LevelBarSmoother.step(bars, level: 0, now: 0, reduceResourceUsage: false))
        XCTAssertLessThan(bars.max() ?? 1, 0.081)
    }
}
