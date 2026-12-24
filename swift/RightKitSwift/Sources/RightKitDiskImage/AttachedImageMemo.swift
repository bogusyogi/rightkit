#if os(macOS)
import Foundation

/// Which volumes are mounted disk images, looked up once per volume id.
public final class AttachedImageMemo: @unchecked Sendable {
    private let engine: DiskImageEngine
    private let lock = NSLock()
    private var looked = Set<String>()
    private var images = Set<String>()

    public init(engine: DiskImageEngine) { self.engine = engine }

    public func classify(id: String, mountURL: URL) {
        lock.lock()
        defer { lock.unlock() }
        guard looked.insert(id).inserted else { return }
        if engine.isAttachedImage(mountedAt: mountURL) { images.insert(id) }
    }

    /// False for a volume that was not classified yet.
    public func isImage(id: String) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return images.contains(id)
    }
}
#endif
