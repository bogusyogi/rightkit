#if os(macOS)
import AppKit

/// File icons loaded off the main thread and kept for ten minutes.
public final class RightKitIconCache: @unchecked Sendable {
    private final class Entry {
        let image: NSImage
        let loaded = Date()
        init(_ image: NSImage) { self.image = image }
    }

    private static let maxAge: TimeInterval = 600
    private let cache = NSCache<NSString, Entry>()
    private let lock = NSLock()
    private var pending = Set<String>()
    private let queue: DispatchQueue
    public var onLoad: (() -> Void)?

    public init(queueLabel: String) {
        queue = DispatchQueue(label: queueLabel, qos: .userInitiated)
        cache.countLimit = 512
    }

    public func icon(forFile path: String) -> NSImage? {
        let key = path as NSString
        if let entry = cache.object(forKey: key) {
            if Date().timeIntervalSince(entry.loaded) > Self.maxAge { preload([path]) }
            return entry.image
        }
        preload([path])
        return nil
    }

    public func preload(_ paths: [String], then done: (() -> Void)? = nil) {
        let now = Date()
        let wanted = Set(paths).filter { path in
            guard let entry = cache.object(forKey: path as NSString) else { return true }
            return now.timeIntervalSince(entry.loaded) > Self.maxAge
        }
        lock.lock()
        let fresh = wanted.filter { pending.insert($0).inserted }
        lock.unlock()
        nonisolated(unsafe) let finished = done
        guard !fresh.isEmpty else {
            if finished != nil { DispatchQueue.main.async { finished?() } }
            return
        }
        queue.async { [self] in
            for path in fresh {
                let image = Self.load(path)
                cache.setObject(Entry(image), forKey: path as NSString)
                lock.lock()
                pending.remove(path)
                lock.unlock()
            }
            DispatchQueue.main.async { [self] in
                onLoad?()
                finished?()
            }
        }
    }

    private static func load(_ path: String) -> NSImage {
        let image = NSWorkspace.shared.icon(forFile: path)
        var rect = NSRect(x: 0, y: 0, width: 56, height: 56)
        _ = image.cgImage(forProposedRect: &rect, context: nil, hints: nil)
        return image
    }
}
#endif
