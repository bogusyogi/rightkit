#if os(macOS)
import ApplicationServices
import Carbon.HIToolbox
import CoreGraphics
import CoreMedia
import Foundation
@preconcurrency import ScreenCaptureKit

/// The capture, encoder and injector of one run. All mutable state is confined to `queue`.
final class RightKitRemoteDesktopCapture: NSObject, SCStreamOutput, SCStreamDelegate, @unchecked Sendable {
    private let queue = DispatchQueue(label: "rightkit.remote-desktop.host", qos: .userInteractive)
    private let onEvent: @Sendable (RightKitRemoteDesktopEvent) -> Void
    private var configuration: RightKitRemoteDesktopConfiguration
    private let injector = RightKitRemoteDesktopInjector()

    private var activeStream: SCStream?
    private var encoder: RightKitRemoteDesktopEncoder?
    private var timer: (any DispatchSourceTimer)?
    private var latest: CVPixelBuffer?
    private var bounds = CGRect.null
    private var pixelSize = CGSize.zero
    private var epoch: UInt32 = 0
    private var locked = false
    private var secureInput = false
    private var controlEnabled = false
    private var keyframeNeeded = true
    private var unsent = false
    private var inFlight = 0
    private var stopped = false

    init(
        configuration: RightKitRemoteDesktopConfiguration,
        onEvent: @escaping @Sendable (RightKitRemoteDesktopEvent) -> Void
    ) {
        self.configuration = configuration
        self.onEvent = onEvent
    }

    // MARK: Lifecycle

    func start() async throws {
        guard CGPreflightScreenCaptureAccess() else { throw RightKitRemoteDesktopError.screenRecordingNotGranted }
        guard Self.consoleIsUsable() else { throw RightKitRemoteDesktopError.consoleUnavailable }
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        let displayID = queue.sync { configuration.displayID }
        guard let display = content.displays.first(where: { $0.displayID == displayID }) else {
            throw RightKitRemoteDesktopError.displayNotFound
        }
        let filter = SCContentFilter(display: display, excludingWindows: [])
        let created = try queue.sync { () throws -> SCStream in
            guard !stopped else { throw RightKitRemoteDesktopError.stoppedWhileStarting }
            bounds = CGDisplayBounds(displayID)
            pixelSize = Self.pixelSize(of: displayID, bounds: bounds)
            let size = try rebuildEncoder()
            let stream = SCStream(filter: filter, configuration: streamConfiguration(size), delegate: self)
            try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: queue)
            activeStream = stream
            return stream
        }
        try await created.startCapture()
        let cancelled = queue.sync { () -> Bool in
            if stopped { return true }
            announceGeometry()
            secureInput = IsSecureEventInputEnabled()
            if secureInput { onEvent(.secureInput(true)) }
            startTimer()
            return false
        }
        if cancelled {
            try? await created.stopCapture()
            throw RightKitRemoteDesktopError.stoppedWhileStarting
        }
    }

    func stop() async {
        let running = queue.sync { halt(.requested) }
        try? await running?.stopCapture()
    }

    /// Tears down without waiting, for an owner that is going away.
    func shutdown() {
        queue.async { self.fail(.requested) }
    }

    private func fail(_ reason: RightKitRemoteDesktopStopReason) {
        halt(reason)?.stopCapture(completionHandler: { _ in })
    }

    /// Releases input, frees the encoder and returns the stream still to be stopped.
    private func halt(_ reason: RightKitRemoteDesktopStopReason) -> SCStream? {
        let running = activeStream
        activeStream = nil
        guard !stopped else { return running }
        let wasRunning = timer != nil
        stopped = true
        controlEnabled = false
        timer?.cancel()
        timer = nil
        injector.releaseAll()
        latest = nil
        encoder?.invalidate()
        encoder = nil
        if wasRunning { onEvent(.stopped(reason)) }
        return running
    }

    // MARK: Control

    /// Input is refused until enabled, and enabling needs a running capture and the Accessibility grant.
    func setControlEnabled(_ enabled: Bool) -> Bool {
        queue.sync {
            if !enabled { injector.releaseAll() }
            controlEnabled = enabled && timer != nil && AXIsProcessTrusted()
            return controlEnabled
        }
    }

    func inject(_ input: RightKitRemoteDesktopInput, geometryEpoch: UInt32) -> Bool {
        queue.sync {
            refresh()
            guard !stopped, controlEnabled else { return false }
            if case .releaseAll = input { return injector.post(input, in: bounds) }
            guard !locked, geometryEpoch == epoch, AXIsProcessTrusted() else { return false }
            return injector.post(input, in: bounds)
        }
    }

    func requestKeyframe() {
        queue.async {
            self.keyframeNeeded = true
            self.encodeLatest()
        }
    }

    func setBitrate(_ bitsPerSecond: Int) {
        queue.async {
            self.configuration.bitsPerSecond = RightKitRemoteDesktopConfiguration.clampedBitrate(bitsPerSecond)
            self.encoder?.setBitrate(self.configuration.bitsPerSecond)
        }
    }

    // MARK: Watching the display and the session

    private func startTimer() {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + .milliseconds(250), repeating: .milliseconds(250))
        timer.setEventHandler { [weak self] in self?.tick() }
        timer.resume()
        self.timer = timer
    }

    private func tick() {
        guard CGPreflightScreenCaptureAccess() else { return fail(.screenRecordingRevoked) }
        refresh()
        if unsent || keyframeNeeded { encodeLatest() }
    }

    private func refresh() {
        guard !stopped, timer != nil else { return }
        let displayID = configuration.displayID
        guard CGDisplayIsOnline(displayID) != 0 else { return fail(.displayLost) }

        let nowLocked = !Self.consoleIsUsable()
        if nowLocked != locked {
            locked = nowLocked
            if locked {
                injector.releaseAll()
                latest = nil
            }
            keyframeNeeded = true
            onEvent(.locked(locked))
        }

        let nowSecure = IsSecureEventInputEnabled()
        if nowSecure != secureInput {
            secureInput = nowSecure
            onEvent(.secureInput(nowSecure))
        }

        let nowBounds = CGDisplayBounds(displayID)
        let nowPixels = Self.pixelSize(of: displayID, bounds: nowBounds)
        if nowBounds != bounds || nowPixels != pixelSize { changeGeometry(nowBounds, nowPixels) }
    }

    private func changeGeometry(_ newBounds: CGRect, _ newPixels: CGSize) {
        injector.releaseAll()
        bounds = newBounds
        pixelSize = newPixels
        latest = nil
        do {
            let size = try rebuildEncoder()
            activeStream?.updateConfiguration(streamConfiguration(size), completionHandler: { [weak self] error in
                guard let self, let error else { return }
                let message = error.localizedDescription
                self.queue.async { self.fail(.captureFailed(message)) }
            })
            announceGeometry()
        } catch {
            fail(.captureFailed(String(describing: error)))
        }
    }

    private func announceGeometry() {
        guard let encoder else { return }
        onEvent(.geometry(.init(epoch: epoch, width: encoder.width, height: encoder.height)))
    }

    /// A new epoch and an encoder of its size; the next frame is a keyframe.
    private func rebuildEncoder() throws -> (width: Int, height: Int) {
        let size = RightKitRemoteDesktopRules.encodedSize(
            pixelWidth: pixelSize.width, pixelHeight: pixelSize.height, maximumHeight: configuration.maximumHeight)
        encoder?.invalidate()
        encoder = nil
        epoch &+= 1
        inFlight = 0
        unsent = false
        keyframeNeeded = true
        encoder = try RightKitRemoteDesktopEncoder(
            width: size.width, height: size.height,
            framesPerSecond: configuration.framesPerSecond, bitsPerSecond: configuration.bitsPerSecond)
        return size
    }

    private func streamConfiguration(_ size: (width: Int, height: Int)) -> SCStreamConfiguration {
        let result = SCStreamConfiguration()
        result.width = size.width
        result.height = size.height
        result.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(configuration.framesPerSecond))
        result.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        result.queueDepth = 5
        result.showsCursor = true
        result.capturesAudio = false
        return result
    }

    private static func consoleIsUsable() -> Bool {
        guard let session = CGSessionCopyCurrentDictionary() as? [String: Any] else { return false }
        let onConsole = session["kCGSSessionOnConsoleKey"] as? Bool ?? false
        let screenLocked = session["CGSSessionScreenIsLocked"] as? Bool ?? false
        return onConsole && !screenLocked
    }

    private static func pixelSize(of displayID: CGDirectDisplayID, bounds: CGRect) -> CGSize {
        var scale = 1.0
        if let mode = CGDisplayCopyDisplayMode(displayID), mode.width > 0 {
            scale = Double(mode.pixelWidth) / Double(mode.width)
        }
        return CGSize(width: bounds.width * scale, height: bounds.height * scale)
    }

    // MARK: Frames

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen, sampleBuffer.isValid else { return }
        // A frame can arrive before the next tick has noticed a lock or an unlock.
        refresh()
        guard !stopped, !locked,
              let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false)
                  as? [[SCStreamFrameInfo: Any]],
              let status = attachments.first?[.status] as? Int,
              SCFrameStatus(rawValue: status) == .complete,
              let image = CMSampleBufferGetImageBuffer(sampleBuffer),
              CVPixelBufferGetWidth(image) == encoder?.width,
              CVPixelBufferGetHeight(image) == encoder?.height
        else { return }
        latest = image
        encodeLatest()
    }

    func stream(_ stream: SCStream, didStopWithError error: any Error) {
        let message = error.localizedDescription
        queue.async { self.fail(.captureFailed(message)) }
    }

    /// Encodes the newest picture, also for a keyframe of an unchanging screen. A frame is skipped, before
    /// it reaches the encoder, while two are still in flight.
    private func encodeLatest() {
        guard !stopped, !locked, let encoder, let image = latest else { return }
        guard inFlight < 2 else {
            unsent = true
            return
        }
        unsent = false
        let force = keyframeNeeded
        keyframeNeeded = false
        inFlight += 1
        let time = CMClockGetTime(CMClockGetHostTimeClock())
        let micros = UInt64(max(0, CMTimeGetSeconds(time) * 1_000_000))
        let (width, height, frameEpoch) = (encoder.width, encoder.height, epoch)
        let status = encoder.encode(image, at: time, forceKeyframe: force) { [weak self] output in
            guard let self else { return }
            self.queue.async {
                guard !self.stopped, frameEpoch == self.epoch else { return }
                self.inFlight -= 1
                switch output {
                case let .accessUnit(data, isKeyframe):
                    guard !self.locked else { return }
                    self.onEvent(.frame(.init(
                        data: data, isKeyframe: isKeyframe, timestampMicroseconds: micros,
                        width: width, height: height, geometryEpoch: frameEpoch)))
                case .dropped:
                    if force { self.keyframeNeeded = true }
                case let .failed(status):
                    self.fail(.encoderFailed(status))
                }
            }
        }
        if status != noErr { fail(.encoderFailed(status)) }
    }
}
#endif
