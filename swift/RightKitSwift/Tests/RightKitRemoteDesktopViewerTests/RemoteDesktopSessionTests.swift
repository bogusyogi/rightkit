import CoreGraphics
import Foundation
import Testing
@testable import RightKitRemoteDesktopViewer

@MainActor
private final class RecordingTransport: RemoteDesktopTransport {
    var sent: [RemoteDesktopInput] = []
    func start() -> AsyncStream<RemoteDesktopEvent> { AsyncStream { $0.finish() } }
    func requestControl() {}
    func releaseControl() {}
    func send(_ input: RemoteDesktopInput) { sent.append(input) }
    func requestKeyframe() {}
    func confirmGeometry(_ geometry: UInt32) {}
    func stop() {}
}

@MainActor
private final class AcceptingSink: RemoteDesktopVideoSink {
    func show(_ accessUnit: Data) -> Bool { true }
    func clear() {}
}

private final class Clock {
    var time = Date(timeIntervalSince1970: 0)
}

@MainActor
@Test func controlNeedsAnExplicitRequestAndAStalePictureReleasesEverything() {
    let transport = RecordingTransport()
    let sink = AcceptingSink()
    let clock = Clock()
    let session = RemoteDesktopSession(transport: transport, now: { clock.time })
    session.sink = sink
    session.apply(.path(.direct))
    session.apply(.frame(RemoteDesktopFrame(data: Data(), geometry: 1)))

    session.apply(.control(true))
    session.send(.button(.left, down: true, x: 0, y: 0))
    #expect(transport.sent.isEmpty)

    session.requestControl()
    session.apply(.control(true))
    session.toggle(.control)
    clock.time += RemoteDesktopSession.staleAfter + 1
    session.checkFreshness()

    #expect(session.picture == .stale)
    #expect(!session.controlling)
    #expect(transport.sent == [.key(0xE0, down: true), .key(0xE0, down: false)])
}

@Test func annexBSplitsBothStartCodesAndPrefixesSlicesWithLengths() {
    let unit = AnnexBAccessUnit(Data([0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 1, 0x65, 3, 4]))
    #expect(unit.sps == Data([0x67, 1]))
    #expect(unit.pps == Data([0x68, 2]))
    #expect(unit.keyframe)
    #expect(unit.avcc == Data([0, 0, 0, 3, 0x65, 3, 4]))
}

@Test func viewportMapsLetterboxedAndZoomedPointsOntoTheDisplay() {
    var viewport = RemoteDesktopViewport()
    viewport.content = CGSize(width: 200, height: 100)
    viewport.container = CGSize(width: 100, height: 100)
    #expect(viewport.normalized(CGPoint(x: 50, y: 25)) == CGPoint(x: 0.5, y: 0))
    viewport.zoom(by: 2, around: CGPoint(x: 0, y: 50))
    #expect(viewport.normalized(CGPoint(x: 0, y: 50)) == CGPoint(x: 0, y: 0.5))
}
