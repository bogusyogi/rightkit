#if os(macOS)
import AppKit
import Foundation

/// The words the sharing banner shows. `viewing` and `controlling` name the device with `%@`.
public struct RightKitRemoteDesktopBannerWords: Sendable {
    public var viewing: String
    public var controlling: String
    public var asks: String
    public var allow: String
    public var endControl: String
    public var stop: String

    public init(viewing: String, controlling: String, asks: String, allow: String, endControl: String, stop: String) {
        self.viewing = viewing
        self.controlling = controlling
        self.asks = asks
        self.allow = allow
        self.endControl = endControl
        self.stop = stop
    }
}

private enum Tag {
    static let start: UInt8 = 1, stop: UInt8 = 2, keyframe: UInt8 = 3, bitrate: UInt8 = 4, input: UInt8 = 5, banner: UInt8 = 6
    static let displays: UInt8 = 65, frame: UInt8 = 66, stopPressed: UInt8 = 67, allowControl: UInt8 = 68
    static let endControl: UInt8 = 69, locked: UInt8 = 70
}

private struct Message: Decodable, Sendable {
    var display: UInt32?
    var bitrate: Int?
    var kind: String?
    var x: Double?
    var y: Double?
    var button: UInt8?
    var down: Bool?
    var dx: Int32?
    var dy: Int32?
    var code: UInt16?
    var state: String?
    var device: String?
    var asking: Bool?
}

/// The engine's socket. Writes are serialised on their own queue.
private final class Pipe: @unchecked Sendable {
    private let descriptor: Int32
    private let writes = DispatchQueue(label: "rightkit.remote-desktop.write")
    private let lock = NSLock()
    private var epoch: UInt32 = 0

    var geometryEpoch: UInt32 {
        get { lock.lock(); defer { lock.unlock() }; return epoch }
        set { lock.lock(); epoch = newValue; lock.unlock() }
    }

    init?(path: String) {
        let descriptor = socket(AF_UNIX, SOCK_STREAM, 0)
        guard descriptor >= 0 else { return nil }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8)
        guard bytes.count < MemoryLayout.size(ofValue: address.sun_path) else { close(descriptor); return nil }
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: bytes) }
        let connected = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(descriptor, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard connected == 0 else { close(descriptor); return nil }
        var one: Int32 = 1
        setsockopt(descriptor, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
        self.descriptor = descriptor
    }

    deinit { close(descriptor) }

    func send(_ tag: UInt8, _ payload: Data = Data()) {
        writes.async { [self] in
            var message = Data([tag])
            withUnsafeBytes(of: UInt32(payload.count).littleEndian) { message.append(contentsOf: $0) }
            message.append(payload)
            message.withUnsafeBytes { buffer in
                var sent = 0
                while sent < buffer.count {
                    let count = write(descriptor, buffer.baseAddress! + sent, buffer.count - sent)
                    if count <= 0 { return }
                    sent += count
                }
            }
        }
    }

    private func exactly(_ count: Int) -> Data? {
        var data = Data(count: count)
        var got = 0
        while got < count {
            let more = data.withUnsafeMutableBytes { read(descriptor, $0.baseAddress! + got, count - got) }
            if more <= 0 { return nil }
            got += more
        }
        return data
    }

    func next() -> (tag: UInt8, payload: Data)? {
        guard let head = exactly(5) else { return nil }
        let length = head.dropFirst().reversed().reduce(0) { $0 << 8 | Int($1) }
        guard length <= 64 * 1024, let payload = exactly(length) else { return nil }
        return (head[head.startIndex], payload)
    }
}

/// Watches the console's lock from the start of a session to its end, apart from capture, and is the one
/// sender of `locked`. All mutable state is confined to `queue`.
private final class LockMonitor: @unchecked Sendable {
    private let queue = DispatchQueue(label: "rightkit.remote-desktop.lock")
    private let pipe: Pipe
    private var watch = RightKitRemoteDesktopLockWatch()
    private var timer: (any DispatchSourceTimer)?

    init(pipe: Pipe) {
        self.pipe = pipe
    }

    func sessionBegan() {
        queue.async {
            self.watch.sessionBegan()
            guard self.timer == nil else { return }
            let timer = DispatchSource.makeTimerSource(queue: self.queue)
            timer.schedule(deadline: .now(), repeating: .milliseconds(250))
            timer.setEventHandler { [weak self] in
                self?.tell(!RightKitRemoteDesktopCapture.consoleIsUsable())
            }
            timer.resume()
            self.timer = timer
        }
    }

    func sessionEnded() {
        queue.async {
            self.watch.sessionEnded()
            self.timer?.cancel()
            self.timer = nil
        }
    }

    /// A lock that capture, or a start that failed, noticed before the next tick.
    func observe(locked: Bool) {
        queue.async { self.tell(locked) }
    }

    private func tell(_ locked: Bool) {
        guard let news = watch.observe(locked: locked) else { return }
        pipe.send(Tag.locked, Data([news ? 1 : 0]))
    }
}

/// Connects the capture host to the engine's socket, and shows the banner with Stop while a device
/// is connected. It reconnects when the engine restarts.
public final class RightKitRemoteDesktopBridge: @unchecked Sendable {
    private let path: String
    private let words: RightKitRemoteDesktopBannerWords

    public init(path: String, words: RightKitRemoteDesktopBannerWords) {
        self.path = path
        self.words = words
    }

    public func start() {
        let thread = Thread { [self] in
            while true {
                if let pipe = Pipe(path: path) { serve(pipe) }
                Thread.sleep(forTimeInterval: 3)
            }
        }
        thread.name = "rightkit.remote-desktop.bridge"
        thread.start()
    }

    private static func displays() -> Data {
        let rows: [[String: Int]] = RightKitRemoteDesktopHost.activeDisplayIDs().map { id in
            let bounds = CGDisplayBounds(id)
            let scale = CGDisplayCopyDisplayMode(id).map { $0.width > 0 ? $0.pixelWidth * 100 / $0.width : 100 } ?? 100
            return ["id": Int(id), "width": Int(bounds.width), "height": Int(bounds.height), "scalePercent": scale]
        }
        return (try? JSONSerialization.data(withJSONObject: rows, options: .sortedKeys)) ?? Data()
    }

    private func serve(_ pipe: Pipe) {
        let lockMonitor = LockMonitor(pipe: pipe)
        let host = RightKitRemoteDesktopHost { event in
            switch event {
            case let .frame(frame):
                var payload = Data()
                withUnsafeBytes(of: frame.timestampMicroseconds.littleEndian) { payload.append(contentsOf: $0) }
                payload.append(frame.data)
                pipe.send(Tag.frame, payload)
            case let .geometry(geometry):
                pipe.geometryEpoch = geometry.epoch
            case let .locked(locked):
                lockMonitor.observe(locked: locked)
            case .secureInput:
                // Not forwarded: neither the engine's socket nor its viewer protocol has a message for it.
                break
            case let .stopped(reason):
                if reason != .requested { pipe.send(Tag.stopPressed) }
            }
        }
        let (stream, feed) = AsyncStream<(UInt8, Data)>.makeStream()
        let words = words
        let work = Task { @MainActor in
            let banner = RemoteDesktopBanner(words: words) { pipe.send($0) }
            for await (tag, payload) in stream {
                let message = (try? JSONDecoder().decode(Message.self, from: payload)) ?? Message()
                switch tag {
                case Tag.start:
                    guard let display = message.display else { break }
                    lockMonitor.sessionBegan()
                    let configuration = RightKitRemoteDesktopConfiguration(
                        displayID: display, bitsPerSecond: message.bitrate ?? 4_000_000)
                    do {
                        try await host.start(configuration)
                    } catch RightKitRemoteDesktopError.consoleUnavailable {
                        // Locked before the engine knew: it waits for the unlock instead of ending.
                        lockMonitor.observe(locked: true)
                    } catch {
                        pipe.send(Tag.stopPressed)
                    }
                case Tag.stop:
                    await host.stop()
                case Tag.keyframe:
                    await host.requestKeyframe()
                case Tag.bitrate:
                    let value = payload.reversed().reduce(0) { $0 << 8 | Int($1) }
                    await host.setBitrate(value)
                case Tag.input:
                    if let input = Self.input(message) {
                        _ = await host.inject(input, geometryEpoch: pipe.geometryEpoch)
                    }
                case Tag.banner:
                    // The banner is hidden before a device connects and when the session ends. Capture's
                    // stop does not end the session: the engine stops capture while the screen is locked.
                    if message.state ?? "hidden" == "hidden" {
                        lockMonitor.sessionEnded()
                    } else {
                        lockMonitor.sessionBegan()
                    }
                    _ = await host.setControlEnabled(message.state == "controlling")
                    banner.show(state: message.state ?? "hidden", device: message.device ?? "", asking: message.asking ?? false)
                default:
                    break
                }
            }
            lockMonitor.sessionEnded()
            await host.stop()
            banner.show(state: "hidden", device: "", asking: false)
        }
        pipe.send(Tag.displays, Self.displays())
        let observer = NotificationCenter.default.addObserver(
            forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: nil
        ) { _ in pipe.send(Tag.displays, Self.displays()) }
        defer { NotificationCenter.default.removeObserver(observer) }
        while let message = pipe.next() { feed.yield((message.tag, message.payload)) }
        feed.finish()
        _ = work
    }

    private static func input(_ message: Message) -> RightKitRemoteDesktopInput? {
        switch message.kind {
        case "move":
            guard let x = message.x, let y = message.y else { return nil }
            return .pointerMove(x: x, y: y)
        case "button":
            guard let button = message.button.flatMap(RightKitRemoteDesktopButton.init(rawValue:)),
                  let down = message.down, let x = message.x, let y = message.y else { return nil }
            return .button(button, down: down, x: x, y: y, clickCount: 1)
        case "scroll":
            return .scroll(deltaX: message.dx ?? 0, deltaY: message.dy ?? 0)
        case "key":
            guard let code = message.code, let down = message.down else { return nil }
            return .key(code: code, down: down)
        default:
            return nil
        }
    }
}

/// A small panel above every window and space while a device sees this screen.
@MainActor
private final class RemoteDesktopBanner: NSObject {
    private let words: RightKitRemoteDesktopBannerWords
    private let send: (UInt8) -> Void
    private var panel: NSPanel?

    init(words: RightKitRemoteDesktopBannerWords, send: @escaping (UInt8) -> Void) {
        self.words = words
        self.send = send
    }

    func show(state: String, device: String, asking: Bool) {
        panel?.orderOut(nil)
        panel = nil
        guard state != "hidden" else { return }
        let controlling = state == "controlling"
        let format = controlling ? words.controlling : asking ? words.asks : words.viewing
        var views: [NSView] = [NSTextField(labelWithString: format.replacingOccurrences(of: "%@", with: device))]
        if controlling {
            views.append(NSButton(title: words.endControl, target: self, action: #selector(endControl)))
        } else if asking {
            views.append(NSButton(title: words.allow, target: self, action: #selector(allow)))
        }
        views.append(NSButton(title: words.stop, target: self, action: #selector(stopSharing)))
        let row = NSStackView(views: views)
        row.spacing = 12
        row.edgeInsets = NSEdgeInsets(top: 10, left: 14, bottom: 10, right: 14)
        let size = row.fittingSize
        let next = NSPanel(contentRect: NSRect(origin: .zero, size: size),
                           styleMask: [.titled, .nonactivatingPanel, .utilityWindow], backing: .buffered, defer: false)
        next.contentView = row
        next.level = .screenSaver
        next.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        next.hidesOnDeactivate = false
        next.isReleasedWhenClosed = false
        if let screen = NSScreen.main?.visibleFrame {
            next.setFrameOrigin(NSPoint(x: screen.midX - size.width / 2, y: screen.minY + 24))
        }
        next.orderFrontRegardless()
        panel = next
    }

    @objc private func allow() { send(Tag.allowControl) }
    @objc private func endControl() { send(Tag.endControl) }
    @objc private func stopSharing() { send(Tag.stopPressed) }
}
#endif
