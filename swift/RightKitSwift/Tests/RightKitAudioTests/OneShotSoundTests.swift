#if canImport(AVFoundation)
import XCTest
import RightKitAudio

final class OneShotSoundTests: XCTestCase {
    @MainActor
    func testMissingFileThrows() async {
        let url = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent(UUID().uuidString + ".wav")
        do {
            try await RightKitOneShotSound.play(contentsOf: url)
            XCTFail("expected an error")
        } catch {}
    }
}
#endif
